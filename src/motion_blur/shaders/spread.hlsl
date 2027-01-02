// From blocks to pixels: each takes the vector of a block near it that fits
// best, or stands still. Pixels of another colour do not count, so the edge of
// a weapon or a letter is found to the pixel.

Texture2D<float4> Now : register(t0);
Texture2D<float4> Then : register(t1);
Texture2D<float4> Found : register(t2);
// How the camera turned.
Texture2D<float4> Bend : register(t3);
// The way, how well it fits, and whether standing still fits just as well (1).
// Otherwise up to 0.4 where other ways fit as well, as in the middle of a wall.
RWTexture2D<float4> Moves : register(u0);

// Blocks next to an edge often follow what is on the other side of it, so some
// further away are tried as well.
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

// How badly two ways fit what is around a pixel: nine of 5 x 5 tell, spread
// evenly.
float2 cost(int2 p, int2 size, float3 here, float2 one, float2 other) {
    float2 sum = 0.0;
    float all_weight = 0.0;
    [unroll] for (int i = 0; i < 25; i += 3) {
        int2 o = int2(i % 5, i / 5) - 2, q = clamp(p + o, int2(0, 0), size - 1);
        float3 c = Now.Load(int3(q, 0)).xyz;
        float weight = counts(c, here, o);
        all_weight += weight;
        sum += weight * float2(differs(c, q + one, size), differs(c, q + other, size));
    }
    return sum / all_weight;
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 size = Target, grid = size_of(Found), p = int2(id.xy);
    if (any(p >= size)) return;
    float2 g = (float2(p) + 0.5) / BLOCK - 0.5;
    int2 first = int2(floor(g));
    float2 part = g - first;
    // Of the four blocks around it, the nearest first, and how near each is.
    int2 nearest = part < 0.5 ? int2(0, 0) : int2(1, 1), farthest = 1 - nearest;
    float2 close = max(part, 1.0 - part), away = 1.0 - close;
    float2 a = at(Found, first + nearest, grid).xy, b = at(Found, first + int2(farthest.x, nearest.y), grid).xy;
    float2 c = at(Found, first + int2(nearest.x, farthest.y), grid).xy, d = at(Found, first + farthest, grid).xy;
    float4 near = float4(close.x * close.y, away.x * close.y, close.x * away.y, away.x * away.y);

    float3 here = Now.Load(int3(p, 0)).xyz;
    float2 costs = cost(p, size, here, 0.0, a);
    float still = costs.x, fits = still, lowest = still + 0.008;
    float2 best = 0.0;
    // All that were tried, and what they cost.
    float3 tried[6];
    int count = 0;
    tried[count++] = float3(0.0, 0.0, still);
    tried[count++] = float3(a, costs.y);
    // In an even area everything fits: then the nearest block counts.
    if (costs.y + 0.004 * (1.0 - near.x) < lowest) {
        lowest = costs.y + 0.004 * (1.0 - near.x);
        fits = costs.y;
        best = a;
    }
    [branch] if (length(b - a) + length(c - a) + length(d - a) > 0.0) {
        costs = cost(p, size, here, b, c);
        float last = cost(p, size, here, d, 0.0).x;
        float3 with = float3(costs, last) + 0.004 * (1.0 - near.yzw);
        tried[count++] = float3(b, costs.x);
        tried[count++] = float3(c, costs.y);
        tried[count++] = float3(d, last);
        if (with.x < lowest) { lowest = with.x; fits = costs.x; best = b; }
        if (with.y < lowest) { lowest = with.y; fits = costs.y; best = c; }
        if (with.z < lowest) { lowest = with.z; fits = last; best = d; }
    }
    // An even wall goes along with anything, so it goes along with the camera.
    float2 camera = bent(Bend, (float2(p) + 0.5) / size);
    [branch] if (length(camera - best) > 1.0) {
        float one = cost(p, size, here, camera, camera).x;
        tried[count++] = float3(camera, one);
        if (one - 0.003 < lowest) {
            lowest = one;
            fits = one;
            best = camera;
        }
    }
    [branch] if (fits > 0.01) {
        [loop] for (int f = 0; f < 8; f++) {
            float2 by = at(Found, int2(g + 0.5) + FAR[f], grid).xy;
            if (length(by - best) < 0.3) continue;
            float one = cost(p, size, here, by, by).x;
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
        either = cost(p, size, here, by, by).x > 3.0 * (still + 0.006) ? 1.0 : 0.0;
    }
    if (either == 0.0 && any(best != 0.0)) {
        float second = 1.0;
        [loop] for (int t = 0; t < count; t++) {
            if (length(tried[t].xy - best) > 1.5 + 0.1 * length(best)) second = min(second, tried[t].z);
        }
        either = 0.4 * (1.0 - smoothstep(0.003, 0.012, second - fits));
    }
    // Between blocks that move alike it changes smoothly.
    float4 alike = near * (1.0 - smoothstep(0.5, 2.0, float4(length(a - best), length(b - best), length(c - best), length(d - best))));
    float total = dot(alike, 1.0);
    float2 sum = a * alike.x + b * alike.y + c * alike.z + d * alike.w;
    Moves[id.xy] = float4(all(best == 0.0) || total < 0.05 ? best : sum / total, fits, either);
}
