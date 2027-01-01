// The way of every pixel, to the picture before and to the one after.

// From this picture to the next and back, and the same for the one before.
Texture2D<float4> ToAfter : register(t0);
Texture2D<float4> FromAfter : register(t1);
Texture2D<float4> ToBefore : register(t2);
Texture2D<float4> FromBefore : register(t3);
Texture2D<float4> JudgedAfter : register(t4);
Texture2D<float4> JudgedBefore : register(t5);
// After (x, y) and before (z, w), in pixels of the whole picture.
RWTexture2D<float4> Ways : register(u0);
// How sure it is that something else is there after and before, and how far
// the way is known at all: below 0 where it could as well stand still.
RWTexture2D<float4> Hidden : register(u1);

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

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 size = size_of(Ways), p = int2(id.xy);
    if (any(p >= size)) return;
    float4 after = 0.0, before = 0.0;
    // How sure the ways are, and whether the pictures belong together at all.
    float a = 0.0, b = 0.0, pair_after = 0.0, pair_before = 0.0;
    if (After) {
        after = ToAfter.Load(int3(p, 0));
        pair_after = JudgedAfter.Load(int3(0, 0, 0)).x;
        a = trust(after, at(FromAfter, int2(round(float2(p) + after.xy)), size)) * pair_after;
    }
    if (Before) {
        before = ToBefore.Load(int3(p, 0));
        pair_before = JudgedBefore.Load(int3(0, 0, 0)).x;
        b = trust(before, at(FromBefore, int2(round(float2(p) + before.xy)), size)) * pair_before;
    }
    float4 was = after;
    float was_sure = a;
    float open_after = settle(after, a, before, b, pair_after);
    float open_before = settle(before, b, was, was_sure, pair_before);
    float sure = max(a * (1.0 - open_after), b * (1.0 - open_before));
    if (open_after + open_before > 0.0 && sure < 0.5) sure = -1.0;
    // What is hidden on one side goes on as it came from the other.
    float2 on = after.xy * a - before.xy * (1.0 - a) * b * Pace;
    float2 back = before.xy * b - after.xy * (1.0 - b) * a / Pace;
    Ways[id.xy] = float4(on, back) * Scale;
    Hidden[id.xy] = float4((1.0 - a) * b * pair_after, (1.0 - b) * a * pair_before, sure, 0.0);
}
