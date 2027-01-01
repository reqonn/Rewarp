// From blocks to pixels: each takes the vector of a block near it that fits
// best, or stands still. Pixels of another colour do not count, so the edge of
// a weapon or a letter is found to the pixel.

Texture2D<float4> Now : register(t0);
Texture2D<float4> Then : register(t1);
Texture2D<float4> Found : register(t2);
// How the camera turned.
Texture2D<float4> Bend : register(t3);
// The way, how well it fits, and whether standing still fits just as well.
RWTexture2D<float4> Moves : register(u0);

// Blocks next to an edge often follow what is on the other side of it, so some
// further away are tried as well, and then the way of the camera.
static const int2 FAR[8] = { int2(-3, 0), int2(3, 0), int2(0, -3), int2(0, 3), int2(-2, -2), int2(2, -2), int2(-2, 2), int2(2, 2) };

// How much a pixel near `here` says about it.
float counts(float3 c, float3 here, int2 o) {
    float3 other = abs(c - here);
    return exp(-(other.x * 14.0 + (other.y + other.z) * 10.0)) / (1.0 + 0.15 * dot(o, o));
}

float differs(float3 c, float2 where, float2 size) {
    float3 d = abs(c - Then.SampleLevel(Between, (where + 0.5) / size, 0).xyz);
    return min(d.x + 0.5 * (d.y + d.z), 0.25);
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 size = size_of(Now), grid = size_of(Found), p = int2(id.xy);
    if (any(p >= size)) return;
    float2 g = (float2(p) + 0.5) / BLOCK - 0.5;
    int2 first = int2(floor(g));
    float2 part = g - first;
    // Of the four blocks around it, and how near each is.
    float2 tried[4];
    float near[4], cost[4];
    int k;
    [unroll] for (k = 0; k < 4; k++) {
        int2 o = int2(k & 1, k >> 1);
        near[k] = (o.x ? part.x : 1.0 - part.x) * (o.y ? part.y : 1.0 - part.y);
        tried[k] = at(Found, first + o, grid).xy;
        cost[k] = 0.0;
    }
    float3 here = Now.Load(int3(p, 0)).xyz;
    float still = 0.0, all_weight = 0.0;
    int i;
    [loop] for (i = 0; i < 25; i++) {
        int2 o = int2(uint(i) % 5, uint(i) / 5) - 2, q = clamp(p + o, int2(0, 0), size - 1);
        float3 c = Now.Load(int3(q, 0)).xyz;
        float weight = counts(c, here, o);
        all_weight += weight;
        still += weight * differs(c, q, size);
        [unroll] for (k = 0; k < 4; k++) cost[k] += weight * differs(c, q + tried[k], size);
    }
    still /= all_weight;
    float2 best = 0.0;
    float fits = still, lowest = still + 0.008;
    [unroll] for (k = 0; k < 4; k++) {
        float one = cost[k] / all_weight;
        // In an even area everything fits: then the nearest block counts.
        float with = one + 0.004 * (1.0 - near[k]);
        if (with < lowest) {
            lowest = with;
            fits = one;
            best = tried[k];
        }
    }
    [branch] if (fits > 0.01) {
        [loop] for (int f = 0; f < 9; f++) {
            float2 by = f < 8 ? at(Found, int2(g + 0.5) + FAR[f % 8], grid).xy : bent(Bend, (float2(p) + 0.5) / size);
            if (length(by - best) < 0.3) continue;
            float one = 0.0;
            [loop] for (i = 0; i < 25; i++) {
                int2 o = int2(uint(i) % 5, uint(i) / 5) - 2, q = clamp(p + o, int2(0, 0), size - 1);
                float3 c = Now.Load(int3(q, 0)).xyz;
                one += counts(c, here, o) * differs(c, q + by, size);
            }
            one /= all_weight;
            if (one + 0.006 < lowest) {
                lowest = one + 0.006;
                fits = one;
                best = by;
            }
        }
    }
    // The marks of a health bar look the same one mark further on. A wall does
    // not, and where all is even it says nothing.
    float either = 0.0;
    [branch] if (any(best != 0.0) && still < fits + 0.004) {
        float2 by = normalize(best) * 1.5;
        float one = 0.0;
        [loop] for (i = 0; i < 25; i++) {
            int2 o = int2(uint(i) % 5, uint(i) / 5) - 2, q = clamp(p + o, int2(0, 0), size - 1);
            float3 c = Now.Load(int3(q, 0)).xyz;
            one += counts(c, here, o) * differs(c, q + by, size);
        }
        either = one / all_weight > 3.0 * (still + 0.006) ? 1.0 : 0.0;
    }
    // Between blocks that move alike it changes smoothly.
    float2 sum = 0.0;
    float total = 0.0;
    [unroll] for (k = 0; k < 4; k++) {
        float alike = near[k] * (1.0 - smoothstep(0.5, 2.0, length(tried[k] - best)));
        sum += tried[k] * alike;
        total += alike;
    }
    Moves[id.xy] = float4(all(best == 0.0) || total < 0.05 ? best : sum / total, fits, either);
}
