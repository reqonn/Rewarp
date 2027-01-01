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
// The place, how sure it is that something else is here after and before, and
// how much speaks for standing still instead.
RWTexture2D<unorm float4> Places : register(u0);

// How different a pixel is from the same one in another picture: in itself, or
// in how it stands out from what is around it. What shines through a letter
// changes only the first, what goes by behind it only the second.
float changes(float3 here, float now, float3 there, Texture2D<float4> around, float2 where) {
    float then = dot(there, LIGHT) - around.SampleLevel(Between, where, 0).x;
    return min(abs(then - now), dot(abs(there - here), 0.333));
}

// Whether there is a line or a letter here, and in the other pictures as well.
float drawn(int2 p, int2 size, float3 here) {
    float2 where = (float2(p) + 0.5) / size;
    float now = dot(here, LIGHT) - Around.SampleLevel(Between, where, 0).x;
    float other = 0.0;
    if (After) other = max(other, changes(here, now, Later.Load(int3(p, 0)).rgb, AroundLater, where));
    if (Before) other = max(other, changes(here, now, Earlier.Load(int3(p, 0)).rgb, AroundEarlier, where));
    return smoothstep(0.02, 0.06, abs(now)) * (1.0 - smoothstep(0.2, 0.45, other / (abs(now) + 0.01)));
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 size = size_of(Picture), level = size_of(Ways), p = int2(id.xy);
    if (any(p >= size)) return;
    float2 g = (float2(p) + 0.5) / Scale - 0.5;
    int2 first = int2(floor(g));
    float2 part = g - first;

    float3 here = Picture.Load(int3(p, 0)).rgb;
    float3 seen[9];
    float weight[9];
    float all_weight = 0.0;
    [loop] for (int i = 0; i < 9; i++) {
        seen[i] = at(Picture, p + int2(i % 3, i / 3) - 1, size).rgb;
        weight[i] = (0.15 + exp(-8.0 * dot(abs(seen[i] - here), 1.0))) * (i == 4 ? 2.0 : 1.0);
        all_weight += weight[i];
    }

    int best = 0;
    float lowest = 1e9, still = 0.0;
    float2 apart = 0.0;
    float4 way[5];
    [loop] for (int m = 0; m < 5; m++) {
        int2 o = int2(m & 1, m >> 1);
        way[m] = m == 4 ? 0.0 : at(Ways, first + o, level);
        bool again = false;
        [loop] for (int n = 0; n < m; n++) again = again || length(way[n] - way[m]) < 0.5;
        if (again) continue;
        // To the picture after, and to the one before.
        float2 cost = 0.0;
        [loop] for (int j = 0; j < 9; j++) {
            float2 q = clamp(p + int2(j % 3, j / 3) - 1, int2(0, 0), size - 1) + 0.5;
            float3 a = After ? abs(seen[j] - Later.SampleLevel(Between, (q + way[m].xy) / size, 0).rgb) : 0.0;
            float3 b = Before ? abs(seen[j] - Earlier.SampleLevel(Between, (q + way[m].zw) / size, 0).rgb) : 0.0;
            cost += weight[j] * min(float2(dot(a, 0.333), dot(b, 0.333)), 0.15);
        }
        cost /= all_weight;
        float with = (cost.x + cost.y) / max(After + Before, 1);
        if (m == 4) {
            bool near = at(Hidden, int2(g + 0.5), level).w > 0.5;
            still = near ? smoothstep(0.004, 0.02, lowest - with) : 0.0;
            if (lowest > with) still = max(still, drawn(p, size, here));
            break;
        }
        with += 0.01 * (1.0 - (o.x ? part.x : 1.0 - part.x) * (o.y ? part.y : 1.0 - part.y));
        if (with < lowest) {
            lowest = with;
            best = m;
            apart = cost;
        }
    }
    float2 hidden = at(Hidden, first + int2(best & 1, best >> 1), level).xy;
    Places[id.xy] = float4(best / 255.0, hidden * smoothstep(0.01, 0.04, apart), still);
}
