// Things move as a whole: single pixels that went astray, and those nobody
// knows anything about, take over the way of what looks alike around them.

Texture2D<float4> Ways : register(t0);
Texture2D<float4> Hidden : register(t1);
Texture2D<float4> Level : register(t2);
RWTexture2D<float4> Calm : register(u0);
// As before, and whether anything around here stands still.
RWTexture2D<float4> Clear : register(u1);

float alike(float4 a, float4 b) {
    float slack = (1.0 + 0.1 * (length(b.xy) + length(b.zw))) * Scale;
    return 1.0 - smoothstep(slack, 2.0 * slack, length(a - b));
}

// Less than a pixel is nothing: thin lines would lose their edge.
bool nothing(float4 way) {
    return length(way.xy) + length(way.zw) < 0.5 * Scale;
}

int2 around(int i) {
    return int2(uint(i) % 5, uint(i) / 5) - 2;
}

// How much a place says about one of colour `here`.
float counts(int2 q, int2 o, int2 size, float3 here, float sure) {
    float3 other = abs(at(Level, q, size).xyz - here);
    return (0.01 + max(sure, 0.0)) * exp(-(other.x * 14.0 + (other.y + other.z) * 10.0)) / (1.0 + 0.15 * dot(o, o));
}

struct Sum {
    float4 way, hidden;
    float weight;
};

// What all those around `p` say that go the way `like`.
Sum gather(int2 p, int apart, int2 size, float3 here, float4 like, out float all_weight, out float still) {
    Sum s = (Sum)0;
    all_weight = 0.0;
    still = 0.0;
    [unroll] for (int i = 0; i < 25; i += 2) {
        int2 o = around(i), q = p + o * apart;
        float4 way = at(Ways, q, size), hidden = at(Hidden, q, size);
        float weight = counts(q, o, size, here, hidden.z);
        all_weight += weight;
        if (nothing(way)) still = 1.0;
        weight *= alike(way, like);
        s.way += way * weight;
        s.hidden += hidden * weight;
        s.weight += weight;
    }
    return s;
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 size = Target, p = int2(id.xy);
    if (any(p >= size)) return;
    float4 own = Ways.Load(int3(p, 0)), known = Hidden.Load(int3(p, 0));
    // From far away only what is not known yet.
    if (Below > 1 && known.z > 0.5) {
        Calm[id.xy] = own;
        Clear[id.xy] = known;
        return;
    }
    float3 here = Level.Load(int3(p, 0)).xyz;
    // What could as well stand still may be the middle of something wide: there
    // it gets closer from its edges every time.
    int apart = known.z < 0.0 ? min(Below * 3, 9) : Below;
    float all_weight, still;
    Sum sum = gather(p, apart, size, here, own, all_weight, still);
    float most = sum.weight * (1.0 + known.z);
    // Most go another way than this one: the one that most of them agree on.
    [branch] if (most < 0.8 * all_weight) {
        float4 best = own;
        [loop] for (int k = 0; k < 25; k += 3) {
            float4 like = at(Ways, p + around(k) * apart, size);
            float agree = 0.0;
            [unroll] for (int i = 0; i < 25; i += 2) {
                int2 o = around(i), q = p + o * apart;
                agree += counts(q, o, size, here, at(Hidden, q, size).z) * alike(at(Ways, q, size), like);
            }
            if (agree > most) {
                most = agree;
                best = like;
            }
        }
        sum = gather(p, apart, size, here, best, all_weight, still);
    }
    float4 calm = sum.weight > 0.0 ? sum.way / sum.weight : own;
    Calm[id.xy] = nothing(calm) ? 0.0 : calm;
    Clear[id.xy] = float4((sum.weight > 0.0 ? sum.hidden / sum.weight : known).xyz, still);
}
