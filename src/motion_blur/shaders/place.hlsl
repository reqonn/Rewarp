// Which way belongs to every single pixel of the picture: that of one of the
// four places around it. Thin letters and edges are smaller than what the ways
// were searched on.

Texture2D<float4> Ways : register(t0);
Texture2D<float4> Hidden : register(t1);
Texture2D<float4> Picture : register(t2);
Texture2D<float4> Later : register(t3);
Texture2D<float4> Earlier : register(t4);
// The same three, smaller.
Texture2D<float4> Around : register(t5);
Texture2D<float4> AroundLater : register(t6);
Texture2D<float4> AroundEarlier : register(t7);
// What the pixels next to each other have in common, from `alike.hlsl`.
Texture2D<float4> Kind : register(t8);
// What may pass by, from `around.hlsl`.
Texture2D<float4> AroundFirst : register(t9);
Texture2D<float4> AroundSecond : register(t10);
Texture2D<float4> Camera : register(t11);
// The place, how sure it is that something else is here after and before, and
// whether it stands still instead (1) or needs a closer look (0.25). 8 more than
// the place: what is next to it goes a very different way.
RWTexture2D<unorm float4> Places : register(u0);

// How different a pixel is from the same one in another picture: in itself, or
// in how it stands out from what is around it. What shines through a letter
// changes only the first, what goes by behind it only the second. And how much it
// stands out there, as a share of how much it does here.
float2 changes(float3 here, float now, float3 there, Texture2D<float4> around, float2 where) {
    float then = dot(there, LIGHT) - around.SampleLevel(Between, where, 0).x;
    return float2(min(abs(then - now), dot(abs(there - here), 0.333)), then / now);
}

// Whether there is a line or a letter here, and in the other pictures as well.
float drawn(int2 p, int2 size, float3 here) {
    float2 where = (float2(p) + 0.5) / size;
    float now = dot(here, LIGHT) - Around.SampleLevel(Between, where, 0).x;
    float there = smoothstep(0.02, 0.06, abs(now));
    [branch] if (there > 0.0) {
        float2 other = 0.0;
        if (After) other = max(other, changes(here, now, Later.Load(int3(p, 0)).rgb, AroundLater, where));
        if (Before) other = max(other, changes(here, now, Earlier.Load(int3(p, 0)).rgb, AroundEarlier, where));
        // Next to something that goes by a plain wall stands out as well, but only
        // in this picture.
        there *= (1.0 - smoothstep(0.2, 0.45, other.x / (abs(now) + 0.01))) * smoothstep(0.2, 0.4, other.y);
    }
    return there;
}

// The pixel and the four next to it.
static const int2 NEAR[5] = { int2(0, 0), int2(-1, 0), int2(1, 0), int2(0, -1), int2(0, 1) };

// The colours there, and how much each of them counts.
typedef float4 Patch[5];

Patch patch_of(float2 where, float3 here) {
    Patch patch;
    float all_weight = 0.0;
    int i;
    [unroll] for (i = 0; i < 5; i++) {
        float3 c = Picture.SampleLevel(Between, where, 0, NEAR[i]).rgb;
        patch[i] = float4(c, (0.15 + exp(-8.0 * dot(abs(c - here), 1.0))) * (i == 0 ? 2.0 : 1.0));
        all_weight += patch[i].w;
    }
    [unroll] for (i = 0; i < 5; i++) patch[i].w /= all_weight;
    return patch;
}

// How badly a way fits, to the picture after and to the one before.
float2 cost(Patch patch, float2 where, float4 way) {
    float2 after = where + way.xy / Target, before = where + way.zw / Target, sum = 0.0;
    [unroll] for (int i = 0; i < 5; i++) {
        float3 a = abs(patch[i].rgb - Later.SampleLevel(Between, after, 0, NEAR[i]).rgb);
        float3 b = abs(patch[i].rgb - Earlier.SampleLevel(Between, before, 0, NEAR[i]).rgb);
        sum += patch[i].w * min(float2(dot(a, 0.333), dot(b, 0.333)), 0.15);
    }
    return sum * float2(After, Before);
}

// How sure it is that something else is here after and before: the colour of this
// pixel is not there at all, and what is there instead came along with what passes
// by. Thin lines never fit exactly and are a little lighter or darker
// every time, but something like them is there.
float2 covered(float3 here, float2 where, float4 way, Others others, float2 costs) {
    float2 off = 0.0;
    [branch] if (any(costs > 0.02)) {
        float2 after = where + way.xy / Target, before = where + way.zw / Target;
        float3 low[2] = { (float3)1.0, (float3)1.0 }, high[2] = { (float3)0.0, (float3)0.0 };
        int i;
        [unroll] for (i = 0; i < 5; i++) {
            float3 a = Later.SampleLevel(Between, after, 0, NEAR[i]).rgb, b = Earlier.SampleLevel(Between, before, 0, NEAR[i]).rgb;
            low[0] = min(low[0], a);
            high[0] = max(high[0], a);
            low[1] = min(low[1], b);
            high[1] = max(high[1], b);
        }
        [unroll] for (i = 0; i < 2; i++) {
            float3 more = (high[i] - low[i]) * 0.5;
            off[i] = dot(abs(here - clamp(here, low[i] - more, high[i] + more)), 0.333);
        }
        float3 a = AroundLater.SampleLevel(Between, after, 0).xyz, b = AroundEarlier.SampleLevel(Between, before, 0).xyz;
        float2 least = 1.0;
        [unroll] for (i = 0; i < 2; i++) {
            float4 other = others.all[i].way;
            float3 c = a - Around.SampleLevel(Between, after - other.xy / Target, 0).xyz;
            float3 d = b - Around.SampleLevel(Between, before - other.zw / Target, 0).xyz;
            if (others.all[i].there) least = min(least, float2(dot(abs(c), 1.0), dot(abs(d), 1.0)));
        }
        off *= 1.0 - smoothstep(0.08, 0.2, least);
    }
    return smoothstep(0.02, 0.06, off) * float2(After, Before);
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 size = Target, level = Source, p = int2(id.xy);
    if (any(p >= size)) return;
    float2 g = (float2(p) + 0.5) / Scale - 0.5;
    int2 first = int2(floor(g));
    float2 part = g - first;
    int2 nearest = part < 0.5 ? int2(0, 0) : int2(1, 1), farthest = 1 - nearest;
    float3 here = Picture.Load(int3(p, 0)).rgb;

    // All the same around here: only a letter could stand still.
    float4 kind = Kind.Load(int3(p / GROUP, 0));
    bool same = kind.x * 2.0 < 0.5 + 0.02 * kind.y && kind.z <= 0.05 && (kind.w < 0.5 || kind.x * 2.0 + kind.y < 0.5);
    float letter = 0.0;
    [branch] if (kind.y >= 0.5) letter = drawn(p, size, here);
    [branch] if (same && letter == 0.0) {
        Places[id.xy] = float4((nearest.x + 2 * nearest.y) / 255.0, 0.0, 0.0, 0.0);
        return;
    }

    // The four around it, the nearest first.
    float4 a = at(Ways, first + nearest, level), b = at(Ways, first + int2(farthest.x, nearest.y), level);
    float4 c = at(Ways, first + int2(nearest.x, farthest.y), level), d = at(Ways, first + farthest, level);
    // Which of them are another way than those before it.
    float slack = 0.5 + 0.02 * length(a);
    float3 apart = float3(length(a - b), length(a - c), length(a - d));
    bool4 another = true;
    another.y = apart.x >= slack;
    another.z = apart.y >= slack && length(b - c) >= slack;
    another.w = apart.z >= slack && length(b - d) >= slack && length(c - d) >= slack;
    bool moves = length(a) >= 0.5 && length(b) >= 0.5 && length(c) >= 0.5 && length(d) >= 0.5;

    // Whether it could stand still instead.
    bool rests = false;
    [branch] if (moves) {
        if (kind.y < 0.5) letter = drawn(p, size, here);
        rests = at(Hidden, int2(g + 0.5), level).w > 0.5;
    } else {
        letter = 0.0;
    }
    float2 hidden = at(Hidden, first + nearest, level).xy;
    // Nothing to choose from.
    [branch] if (!any(another.yzw) && letter == 0.0 && !rests && all(hidden <= 0.05)) {
        Places[id.xy] = float4((nearest.x + 2 * nearest.y) / 255.0, 0.0, 0.0, 0.0);
        return;
    }

    float2 where = (float2(p) + 0.5) / size;
    Patch patch = patch_of(where, here);
    int2 best = nearest;
    float lowest = 1e9;
    float2 costs = 0.0;
    [loop] for (int m = 0; m < 4; m++) {
        // Nothing fits better than what cannot be told apart.
        if (!another[m] || lowest < 0.004) continue;
        int2 o = int2(m & 1 ? farthest.x : nearest.x, m & 2 ? farthest.y : nearest.y);
        float2 own = cost(patch, where, at(Ways, first + o, level));
        float with = (own.x + own.y) / max(After + Before, 1) + 0.01 * (1.0 - (o.x ? part.x : 1.0 - part.x) * (o.y ? part.y : 1.0 - part.y));
        if (with < lowest) {
            lowest = with;
            best = o;
            costs = own;
        }
    }
    bool still = false;
    [branch] if (rests || letter > 0.5) {
        float2 own = cost(patch, where, 0.0);
        float with = (own.x + own.y) / max(After + Before, 1);
        still = lowest - with > (letter > 0.5 ? 0.004 : 0.012);
        if (still) costs = own;
    }
    float4 way = still ? 0.0 : at(Ways, first + best, level);
    hidden = still ? 0.0 : at(Hidden, first + best, level).xy * smoothstep(0.01, 0.04, costs);
    hidden = max(hidden, covered(here, where, way, passes_by(AroundFirst, AroundSecond, Camera, p, way, 0.0), costs));
    bool edge = any(apart > 6.0 + 0.5 * length(a));
    float says = still ? 1.0 : edge || any(hidden > 0.05) ? 0.25 : 0.0;
    Places[id.xy] = float4((best.x + 2 * best.y + (edge ? 8 : 0)) / 255.0, hidden, says);
}
