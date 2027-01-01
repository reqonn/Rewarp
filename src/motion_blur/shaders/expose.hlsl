// What a camera sees while its shutter is open: every pixel collects what
// passes it. Runs twice, first for a short piece of the way and then with that
// for all of it, so long ways are smooth with few samples.

// To collect from: as it is, or in linear light the second time.
Texture2D<float4> From1 : register(t0);
Texture2D<float4> Ways : register(t1);
Texture2D<float4> Places : register(t2);
Texture2D<float4> Around : register(t3);
RWTexture2D<float4> Exposed : register(u0);

struct Spot {
    float4 way;
    float2 hidden;
};

// What is known about a pixel of the picture.
Spot spot(int2 p, int2 level) {
    float3 known = Places.Load(int3(p, 0)).xyz;
    int place = int(known.x * 255.0 + 0.5);
    int2 first = int2(floor((float2(p) + 0.5) / Scale - 0.5));
    Spot s;
    s.way = place == 4 ? 0.0 : at(Ways, first + int2(place & 1, place >> 1), level);
    s.hidden = known.yz;
    return s;
}

// Where something is at a time.
float2 gone(float4 way, float t) {
    return t >= 0.0 ? way.xy * t : way.zw * -t;
}

// Between the pixels on a short way. On a long one that does not show, but the
// light of what is next to it would.
float3 light_at(float2 p, float2 size, bool exact) {
    float2 where = exact ? round(p) : p;
    float3 c = From1.SampleLevel(Between, (where + 0.5) / size, 0).rgb;
#ifdef FIRST
    return c * c;
#else
    return c;
#endif
}

// 1 as long as two things move about the same on the side of `t`.
float alike(float4 a, float4 b, float t) {
    float2 x = (t >= 0.0 ? a.xy : a.zw) * Wide, y = (t >= 0.0 ? b.xy : b.zw) * Wide;
    float slack = 0.75 + 0.15 * length(y);
    return 1.0 - smoothstep(slack, 2.5 * slack, length(x - y));
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 size = size_of(Exposed), p = int2(id.xy);
    if (any(p >= size)) return;
    int2 level = size_of(Ways);
    Spot own = spot(p, level);
    bool passed = max(own.hidden.x, own.hidden.y) > 0.05;
    float4 other = passed ? at(Around, p / (Scale * 16), size_of(Around)) : 0.0;

    float far = length(gone(own.way, From)) + length(gone(own.way, To));
    if (passed) far = max(far, length(gone(other, From)) + length(gone(other, To)));
    int count = clamp(int(ceil(far / 1.5)), 1, Most);
    bool exact = far / (To - From) * Wide * 2.0 > 6.0;

    float3 sum = 0.0;
    float total = 0.0;
    [loop] for (int i = 0; i < count; i++) {
        float t = lerp(From, To, (i + 0.5) / count);
        float2 q = float2(p) - gone(own.way, t);
        float weight = all(q >= 0.0) && all(q <= float2(size - 1)) ? 1.0 : 0.0;
        Spot there = spot(clamp(int2(q + 0.5), int2(0, 0), size - 1), level);
        // Not the same thing: what comes out from behind it is fine, what is in
        // front of it is not.
        weight *= max(alike(there.way, own.way, t), max(there.hidden.x, there.hidden.y));
        float3 light = light_at(q, size, exact);

        // Something else may be over it at that time.
        float cover = passed ? (t > 0.0 ? own.hidden.x : own.hidden.y) : 0.0;
        if (cover > 0.05) {
            float2 q2 = float2(p) - gone(other, t);
            cover *= all(q2 >= 0.0) && all(q2 <= float2(size - 1)) ? 1.0 : 0.0;
            cover *= 1.0 - alike(own.way, other, t);
            cover *= alike(spot(clamp(int2(q2 + 0.5), int2(0, 0), size - 1), level).way, other, t);
            light = lerp(light, light_at(q2, size, exact), cover);
            weight = lerp(weight, 1.0, cover);
        }
        sum += light * weight;
        total += weight;
    }
    // Nothing found: as it was.
    float3 before = light_at(float2(p), size, true);
    Exposed[id.xy] = float4((sum + before * 0.01) / (total + 0.01), 1.0);
}
