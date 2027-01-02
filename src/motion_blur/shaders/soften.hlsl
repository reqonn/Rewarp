// A trace is soft all along its way. Where things pass each other single spots may
// have been taken for something else, and would stay sharp in the middle of it. So
// there every pixel gets some of the light of those before and after it.

// The light of a piece, and how much of it is known.
Texture2D<float4> Exposed : register(t0);
// What moves the furthest over each pixel, as a part of FURTHEST.
Texture2D<float4> Trace : register(t1);
// From `even.hlsl`.
Texture2D<float4> Even : register(t2);

// Shorter traces have no room for such spots, in pixels.
static const float SHORTEST = 6.0;
// As far along the trace as light is taken from, each way: this part of it, but
// not more than so many pixels. And how many of them, each way.
static const float PART = 0.25, MOST_AWAY = 24.0;
static const int TAKEN = 4;
// Where a spot finds out what it is in the middle of: on two rings around it.
static const int NEAR = 5;
static const int2 RING[8] = { int2(-1, 0), int2(1, 0), int2(0, -1), int2(0, 1), int2(-2, -2), int2(2, -2), int2(-2, 2), int2(2, 2) };

float2 trace_at(int2 p) {
    return Trace.Load(int3(p, 0)).xy * FURTHEST;
}

// The light of a pixel times how much of it is known.
float4 softened(int2 p) {
    float4 light = Exposed.Load(int3(p, 0));
    light.rgb *= light.a;
    [branch] if (Even.Load(int3(p / GROUP, 0)).x > 0.5) return light;
    float2 trace = trace_at(p);
    float own = length(trace), far = own;
    [branch] if (far < SHORTEST) return light;
    // The longest trace around it, as long as this one is not much shorter: what
    // hardly moves keeps its edges.
    int i;
    [unroll] for (i = 0; i < 8; i++) {
        float2 other = trace_at(clamp(p + RING[i] * NEAR, int2(0, 0), Target - 1));
        float long = length(other);
        if (long > far && long < 3.0 * own) {
            far = long;
            trace = other;
        }
    }
    float2 apart = trace * min(min(PART, MOST_AWAY / far), 0.5 * own / far) / TAKEN;
    float step = length(apart), all_weight = 1.0;
    [unroll] for (i = -TAKEN; i <= TAKEN; i++) {
        if (i == 0) continue;
        int2 q = p + int2(round(apart * i));
        if (any(q < 0) || any(q >= Target)) continue;
        // Only from what moves so far itself: nothing of what stands still.
        float away = abs(i) * step;
        float weight = (1.0 - abs(i) / (TAKEN + 1.0)) * smoothstep(1.0, 2.5, length(trace_at(q)) / away);
        float4 other = Exposed.Load(int3(q, 0));
        light += float4(other.rgb * other.a, other.a) * weight;
        all_weight += weight;
    }
    return light / all_weight;
}
