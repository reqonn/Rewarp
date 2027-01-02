// What a camera sees while its shutter is open: every pixel collects what
// passes it. Runs twice. The second time it goes all the way in a few steps, and
// the first time over the length of one of these, so that nothing is left out.

// The picture, or what the first run made of it.
Texture2D<float4> Picture : register(t0);
Texture2D<float4> Ways : register(t1);
Texture2D<float4> Places : register(t2);
Texture2D<float4> AroundFirst : register(t3);
Texture2D<float4> AroundSecond : register(t4);
Texture2D<float4> Camera : register(t5);
// From `even.hlsl`.
Texture2D<float4> Even : register(t6);
#ifdef FIRST
RWTexture2D<unorm float4> Exposed : register(u0);
#else
// This picture as it is, and the ones after and before it.
Texture2D<float4> Now : register(t7);
Texture2D<float4> Later : register(t8);
Texture2D<float4> Earlier : register(t9);
RWTexture2D<float4> Exposed : register(u0);
// For `soften.hlsl`.
RWTexture2D<snorm float4> Trace : register(u1);
#endif

// Pixels from one step to the next where everything goes the same way, as long as
// there are not too many, and from one sample to the next within any step.
static const float STEP = 5.0, SAMPLE = 1.0;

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

// How far the shutter is open at a time. It opens and closes slowly, so traces
// have soft ends. The first run is only a moment of it.
float opened(float t) {
#ifdef FIRST
    return 1.0;
#else
    float at = At + t * (t < 0.0 ? RateBefore : RateAfter);
    return 0.5 + 0.5 * cos(3.14159265 * clamp(at, -1.0, 1.0));
#endif
}

float inside(float2 q, float2 size) {
    return all(q >= 0.0) && all(q <= size - 1.0) ? 1.0 : 0.0;
}

// Between the pixels, but not next to something else on a longer way: there its
// light would show.
float3 light_at(float2 p, float2 size, bool exact) {
    float2 where = exact ? round(p) : p;
    float3 c = Picture.SampleLevel(Between, (where + 0.5) / size, 0).rgb;
    return c * c;
}

// The light of a pixel at a time and how much of it is known, with what passes it
// then. `here`: how much what is here now is there at that time as well.
float4 passed(float4 light, Other other, int2 p, float t, float here, int2 size, int2 level, bool longer) {
    float2 q = float2(p) - gone(other.way, t);
    Spot over = spot(clamp(int2(q + 0.5), int2(0, 0), size - 1), level);
    float passes = together(over.way, other.way, t, 0.5);
    // What turns goes a little differently in every place: what is it that gets
    // here from there?
    [branch] if (passes > 0.0) {
        float4 way = over.way;
        q = float2(p) - gone(way, t);
        over = spot(clamp(int2(q + 0.5), int2(0, 0), size - 1), level);
        passes *= together(over.way, way, t, 0.15) * inside(q, size);
    }
    light.rgb = lerp(light.rgb, light_at(q, size, longer && over.edge), passes * lerp(1.0 - here, 1.0, other.front));
    light.a = max(light.a, passes);
    return light;
}

float2 trace_of(float4 way) {
    return gone(way, To) - gone(way, From);
}

#ifndef FIRST
// Whether a pixel looks the same in the other pictures.
bool stays(int2 p) {
    float3 here = Now.Load(int3(p, 0)).rgb;
    float after = dot(abs(Later.Load(int3(p, 0)).rgb - here), 0.333) * After;
    float before = dot(abs(Earlier.Load(int3(p, 0)).rgb - here), 0.333) * Before;
    return max(after, before) < 0.04;
}
#endif

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 size = Target, p = int2(id.xy);
    if (any(p >= size)) return;
    int2 level = size_of(Ways);
    Spot own = spot(p, level);
    float far = length_of(own.way);
    int count = clamp(int(ceil(far / STEP)), 1, Most);

    float4 about = Even.Load(int3(p / GROUP, 0));
    bool even = about.x > 0.5;
    int2 get_here = int2(about.zw * 255.0 + 0.5);
    Others others = (Others)0;
    Other one = (Other)0, two = (Other)0;
    [branch] if (!even) {
        others = passes_by(AroundFirst, AroundSecond, Camera, p, own.way, max(own.hidden.x, own.hidden.y));
        one = others.all[0];
        two = others.all[1];
        one.there = one.there && (get_here.x & one.from);
        two.there = two.there && (get_here.x & two.from);
        if (one.there) far = max(far, length_of(one.way));
        if (two.there) far = max(far, length_of(two.way));
        // In front of everything and standing still: nothing else gets there.
        if (all(own.way == 0.0) && (!one.there || one.front == 0.0) && (!two.there || two.front == 0.0)) far = 0.0;
        count = close_steps(far);
    }
    float from = From, to = To;
#ifdef FIRST
    to = (To - From) * 0.5 / count;
    from = -to;
    count = clamp(int(ceil(far / (count * SAMPLE))), 1, Most);
    even = about.y > 0.5;
    one.there = one.there && (get_here.y & one.from);
    two.there = two.there && (get_here.y & two.from);
#endif
    bool longer = far / (To - From) * Wide * 2.0 > 6.0;

    float3 sum = 0.0;
    // How much light there is, and how much there would be if all was known.
    float total = 0.0, whole = 0.0;
    int i;
    // Everything that passes goes the same way: only the light is needed.
    [branch] if (even) {
        [loop] for (i = 0; i < count; i++) {
            float t = lerp(from, to, (i + 0.5) / count), open = opened(t);
            float2 q = float2(p) - gone(own.way, t);
            float there = inside(q, size) * open;
            sum += light_at(q, size, false) * there;
            total += there;
            whole += open;
        }
        count = 0;
    }
    [loop] for (i = 0; i < count; i++) {
        float t = lerp(from, to, (i + 0.5) / count), open = opened(t);
        float2 q = float2(p) - gone(own.way, t);
        Spot there = spot(clamp(int2(q + 0.5), int2(0, 0), size - 1), level);
        // What is here now is here at that time as well. Where it is not and it was
        // in front, the scenery next to it shows.
        float here = together(there.way, own.way, t, SAME);
        float4 light;
        float beside = others.own_front * with_camera(there.way, others.camera), known = inside(q, size);
        light.a = max(here, max(beside, max(there.hidden.x, there.hidden.y))) * known;
        light.rgb = light_at(q, size, longer && there.edge);
        // Behind what is here nobody sees what passes.
        bool shows = here * known < 1.0;
        [branch] if (one.there && (shows || one.front > 0.0)) light = passed(light, one, p, t, here, size, level, longer);
        [branch] if (two.there && (shows || two.front > 0.0)) light = passed(light, two, p, t, here, size, level, longer);
        sum += light.rgb * light.a * open;
        total += light.a * open;
        whole += open;
    }
    // Nothing found: as it was.
    float3 before = light_at(float2(p), size, true);
    float3 light = (sum + before * 0.01) / (total + 0.01);
#ifdef FIRST
    Exposed[id.xy] = float4(sqrt(light), 1.0);
#else
    // What nobody knows here, such as what comes from beyond the edge, the other
    // pictures tell, if they know it.
    Exposed[id.xy] = float4(light, max(total / max(whole, 0.001), 0.01));
    // What passes in front of it counts as well. But what stands still and is seen
    // in the other pictures too has no trace.
    float2 trace = trace_of(own.way);
    [branch] if (one.there && one.front > 0.0 || two.there && two.front > 0.0) {
        float2 a = one.there && one.front > 0.0 ? trace_of(one.way) : 0.0, b = two.there && two.front > 0.0 ? trace_of(two.way) : 0.0;
        float2 most = dot(a, a) > dot(b, b) ? a : b;
        if (dot(most, most) > dot(trace, trace) && !(length(trace) < 1.0 && stays(p))) trace = most;
    }
    Trace[id.xy] = float4(clamp(trace / FURTHEST, -1.0, 1.0), 0.0, 0.0);
#endif
}
