// The way of every pixel, to the picture before and to the one after.

// From this picture to the next and back, and the same for the one before.
Texture2D<float4> ToAfter : register(t0);
Texture2D<float4> FromAfter : register(t1);
Texture2D<float4> ToBefore : register(t2);
Texture2D<float4> FromBefore : register(t3);
Texture2D<float4> JudgedAfter : register(t4);
Texture2D<float4> JudgedBefore : register(t5);
// The largest level of this picture, of the one after and of the one before.
Texture2D<float4> Now : register(t6);
Texture2D<float4> Later : register(t7);
Texture2D<float4> Earlier : register(t8);
// How the camera turned until the picture after, and back to the one before. Black
// where nobody knows it.
Texture2D<float4> BendAfter : register(t9);
Texture2D<float4> BendBefore : register(t10);
// After (x, y) and before (z, w), in pixels of the whole picture.
RWTexture2D<float4> Ways : register(u0);
// How sure it is that something else is there after and before, and how far
// the way is known at all: below 0 where it could as well stand still.
RWTexture2D<float4> Hidden : register(u1);

// So many steps back along the way are looked at: no exposure goes further.
static const int STEPS = 3;
// Colours that are this close are the same.
static const float SAME = 0.025;

float differs(float3 a, float3 b) {
    float3 d = abs(a - b);
    return d.x + 0.5 * (d.y + d.z);
}

float3 seen(Texture2D<float4> t, float2 p) {
    return t.SampleLevel(Between, (p + 0.5) / Target, 0).xyz;
}

// The camera's way in pixels of the level.
float4 camera_at(float2 p) {
    float2 share = (p + 0.5) / Target;
    float2 after = bent(BendAfter, share), before = bent(BendBefore, share);
    if (all(after == 0.0)) after = -before * Pace;
    if (all(before == 0.0)) before = -after / Pace;
    return float4(after, before);
}

bool with_it(float2 way, float2 camera) {
    return length(way - camera) < 1.5 + 0.2 * length(camera);
}

// Whether what is at a place goes along with the camera, after or before.
bool goes_along(float2 p, float4 camera) {
    int2 q = int2(round(p));
    return After && with_it(at(ToAfter, q, Target).xy, camera.xy) || Before && with_it(at(ToBefore, q, Target).xy, camera.zw);
}

// Whether the same is at a place in another picture, as far as what is around it
// has its colour.
bool rests(Texture2D<float4> other, int2 p, float3 here) {
    if (differs(other.Load(int3(p, 0)).xyz, here) > SAME) return false;
    float sum = 0.0, all_weight = 0.0;
    [unroll] for (int i = 0; i < 9; i++) {
        int2 q = clamp(p + (int2(i % 3, i / 3) - 1) * 2, int2(0, 0), Target - 1);
        float3 c = Now.Load(int3(q, 0)).xyz;
        float weight = exp(-20.0 * differs(c, here));
        sum += weight * min(differs(other.Load(int3(q, 0)).xyz, c), 0.25);
        all_weight += weight;
    }
    return sum < 0.5 * SAME * all_weight;
}

// A black bar at the side of a game is so even that it could as well go along with
// it, and so is the middle of a weapon. But then what is next to it would have to
// get there, and that does not happen: this is in front of the scenery.
bool in_front(Texture2D<float4> other, int2 p, float3 here, bool back) {
    float2 to = p;
    bool answer = false, open = rests(other, p, here);
    [loop] for (int k = 0; k < STEPS && open; k++) {
        float4 camera = camera_at(to);
        float2 from = to;
        [unroll] for (int i = 0; i < 3; i++) {
            from = to - (back ? camera.zw : camera.xy);
            camera = camera_at(from);
        }
        float3 came = seen(other, to);
        open = all(from >= 0.0) && all(from <= Target - 1.0) && goes_along(from, camera) && differs(came, here) < SAME;
        if (!open) break;
        // Nobody knows the way to the pixel.
        float least = 1e9, around = 0.7 + 0.02 * length(from - to);
        [unroll] for (int n = 0; n < 9; n++) least = min(least, differs(seen(Now, from + around * (int2(n % 3, n / 3) - 1)), came));
        answer = least > SAME;
        // The same did get there, so this goes along as well, unless it stops
        // further on.
        open = !answer && differs(seen(Now, from), here) < SAME;
        to = from;
    }
    return answer;
}

// What fits in two places is told by the other pair, if it is clear there. 1
// when it is still open.
float settle(inout float4 way, inout float sure, float4 other, float other_sure, float pair) {
    if (way.w < 0.5) return 0.0;
    if (other_sure < 0.5 || other.w > 0.5) return 1.0;
    if (all(other.xy == 0.0)) {
        way.xy = 0.0;
        sure = pair;
    }
    return 0.0;
}

// How clear a way is: nothing else fits as well.
float clear(float4 way) {
    return 1.0 - saturate(way.w * 2.5);
}

// How sure a way is for something in front of the scenery: it has to be clear, or it
// stands still. What goes back from there says nothing in its even middle.
float in_front_sure(float4 there, float4 back, float2 camera) {
    if (with_it(there.xy, camera)) return 0.0;
    float fits = 1.0 - smoothstep(0.04, 0.1, there.z);
    return max(trust(there, back), fits * (1.0 - clear(back))) * clear(there);
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 size = Target, p = int2(id.xy);
    if (any(p >= size)) return;
    float4 after = 0.0, before = 0.0, from_after = 0.0, from_before = 0.0;
    // How sure the ways are, and whether the pictures belong together at all.
    float a = 0.0, b = 0.0, pair_after = 0.0, pair_before = 0.0;
    if (After) {
        after = ToAfter.Load(int3(p, 0));
        from_after = at(FromAfter, int2(round(float2(p) + after.xy)), size);
        pair_after = JudgedAfter.Load(int3(0, 0, 0)).x;
        a = trust(after, from_after) * pair_after;
    }
    if (Before) {
        before = ToBefore.Load(int3(p, 0));
        from_before = at(FromBefore, int2(round(float2(p) + before.xy)), size);
        pair_before = JudgedBefore.Load(int3(0, 0, 0)).x;
        b = trust(before, from_before) * pair_before;
    }

    float4 camera = camera_at(p);
    bool front = false;
    [branch] if (max(length(camera.xy), length(camera.zw)) * Scale > 2.0) {
        float3 here = Now.Load(int3(p, 0)).xyz;
        if (After && pair_after > 0.5) front = in_front(Later, p, here, false);
        if (Before && pair_before > 0.5 && !front) front = in_front(Earlier, p, here, true);
    }
    if (front) {
        a = After ? in_front_sure(after, from_after, camera.xy) * pair_after : 0.0;
        b = Before ? in_front_sure(before, from_before, camera.zw) * pair_before : 0.0;
        float2 on = after.xy * a - before.xy * (1.0 - a) * b * Pace;
        float2 back = before.xy * b - after.xy * (1.0 - b) * a / Pace;
        Ways[id.xy] = float4(on, back) * Scale;
        Hidden[id.xy] = float4(0.0, 0.0, max(0.3, max(a * clear(after), b * clear(before))), 0.0);
        return;
    }

    float4 was = after;
    float was_sure = a;
    float open_after = settle(after, a, before, b, pair_after);
    float open_before = settle(before, b, was, was_sure, pair_before);
    float clear_after = clear(after), clear_before = clear(before);
    float sure = max(a * (0.1 + 0.9 * clear_after) * (1.0 - open_after), b * (0.1 + 0.9 * clear_before) * (1.0 - open_before));
    if (open_after + open_before > 0.0 && sure < 0.5) sure = -1.0;
    // It went on as it came, and only one of the two is clear.
    [branch] if (a > 0.5 && b > 0.5 && length(after.xy + before.xy * Pace) > 1.5 + 0.3 * length(after.xy)) {
        if (clear_before > clear_after + 0.5) after.xy = -before.xy * Pace;
        else if (clear_after > clear_before + 0.5) before.xy = -after.xy / Pace;
    }
    // What is hidden on one side goes on as it came from the other.
    float2 on = after.xy * a - before.xy * (1.0 - a) * b * Pace;
    float2 back = before.xy * b - after.xy * (1.0 - b) * a / Pace;
    Ways[id.xy] = float4(on, back) * Scale;
    Hidden[id.xy] = float4((1.0 - a) * b * pair_after, (1.0 - b) * a * pair_before, sure, 0.0);
}
