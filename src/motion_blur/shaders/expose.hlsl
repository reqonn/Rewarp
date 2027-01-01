// What a camera sees while its shutter is open: every pixel collects what
// passes it. Runs twice. The second time it goes all the way in a few steps, and
// the first time over the length of one of these, so that nothing is left out.

// The picture, or what the first run made of it.
Texture2D<float4> Picture : register(t0);
Texture2D<float4> Ways : register(t1);
Texture2D<float4> Places : register(t2);
Texture2D<float4> Around : register(t3);
Texture2D<float4> Even : register(t4);
#if defined(FIRST) || defined(ALONE)
RWTexture2D<unorm float4> Exposed : register(u0);
#else
RWTexture2D<float4> Exposed : register(u0);
#endif

// Pixels from one step to the next, as long as there are not too many, and from
// one sample to the next within a step.
static const float STEP = 5.0, SAMPLE = 1.0;
// The same where not everything goes the same way: the edges of things would show
// every single step.
static const float CLOSER = 2.5;
static const int MORE = 16;

struct Spot {
    float4 way;
    float2 hidden;
    // What is right next to it goes a very different way.
    bool edge;
};

// What is known about a pixel of the picture.
Spot spot(int2 p, int2 level) {
    float3 known = Places.Load(int3(p, 0)).xyz;
    int place = int(known.x * 255.0 + 0.5);
    int2 first = int2(floor((float2(p) + 0.5) / Scale - 0.5));
    Spot s;
    s.way = (place & 4) ? 0.0 : at(Ways, first + int2(place & 1, (place >> 1) & 1), level);
    s.hidden = known.yz;
    s.edge = place > 7;
    return s;
}

// Where something is at a time.
float2 gone(float4 way, float t) {
    return t >= 0.0 ? way.xy * t : way.zw * -t;
}

// Between the pixels, but not next to something else on a longer way: there its
// light would show.
float3 light_at(float2 p, float2 size, bool exact) {
    float2 where = exact ? round(p) : p;
    float3 c = Picture.SampleLevel(Between, (where + 0.5) / size, 0).rgb;
    return c * c;
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 size = Target, p = int2(id.xy);
    if (any(p >= size)) return;
    int2 level = size_of(Ways);
    Spot own = spot(p, level);
    bool passed = max(own.hidden.x, own.hidden.y) > 0.05;
    float4 other = passed ? at(Around, p / (Scale * 16), size_of(Around)) : 0.0;

    float far = length(gone(own.way, From)) + length(gone(own.way, To));
    if (passed) far = max(far, length(gone(other, From)) + length(gone(other, To)));
    bool even = Even.Load(int3(p / GROUP, 0)).x > 0.5;
    int count = clamp(int(ceil(far / (even ? STEP : CLOSER))), 1, even ? Most : MORE);
    float from = From, to = To;
#ifdef FIRST
    to = (To - From) * 0.5 / count;
    from = -to;
    count = clamp(int(ceil(far / (count * SAMPLE))), 1, Most);
#endif
    bool longer = far / (To - From) * Wide * 2.0 > 6.0;

    float3 sum = 0.0;
    float total = 0.0;
    int i;
    // Everything that passes goes the same way: only the light is needed.
    [branch] if (even) {
        [loop] for (i = 0; i < count; i++) {
            float2 q = float2(p) - gone(own.way, lerp(from, to, (i + 0.5) / count));
            float weight = all(q >= 0.0) && all(q <= float2(size - 1)) ? 1.0 : 0.0;
            sum += light_at(q, size, false) * weight;
            total += weight;
        }
        count = 0;
    }
    [loop] for (i = 0; i < count; i++) {
        float t = lerp(from, to, (i + 0.5) / count);
        float2 q = float2(p) - gone(own.way, t);
        float weight = all(q >= 0.0) && all(q <= float2(size - 1)) ? 1.0 : 0.0;
        Spot there = spot(clamp(int2(q + 0.5), int2(0, 0), size - 1), level);
        // Not the same thing: what comes out from behind it is fine, what is in
        // front of it is not.
        weight *= max(together(there.way, own.way, t, 0.35), max(there.hidden.x, there.hidden.y));
        float3 light = light_at(q, size, longer && there.edge);

        // Something else may be over it at that time.
        float cover = passed ? (t > 0.0 ? own.hidden.x : own.hidden.y) : 0.0;
        if (cover > 0.05) {
            float2 q2 = float2(p) - gone(other, t);
            cover *= all(q2 >= 0.0) && all(q2 <= float2(size - 1)) ? 1.0 : 0.0;
            Spot over = spot(clamp(int2(q2 + 0.5), int2(0, 0), size - 1), level);
            cover *= together(over.way, other, t, 0.35);
            light = lerp(light, light_at(q2, size, longer && over.edge), cover);
            weight = lerp(weight, 1.0, cover);
        }
        sum += light * weight;
        total += weight;
    }
    // Nothing found: as it was.
    float3 before = light_at(float2(p), size, true);
    float3 light = (sum + before * 0.01) / (total + 0.01);
#if defined(FIRST) || defined(ALONE)
    light = sqrt(light);
#endif
    Exposed[id.xy] = float4(light, 1.0);
}
