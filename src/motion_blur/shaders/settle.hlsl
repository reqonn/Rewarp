// One pixel alone may only look that way by chance: what those around it say
// that look alike counts as well, on whether it stands still, on its way, and on
// what is hidden.

Texture2D<float4> Places : register(t0);
Texture2D<float4> Picture : register(t1);
Texture2D<float4> Ways : register(t2);
// What the pixels next to each other have in common, from `alike.hlsl`.
Texture2D<float4> Kind : register(t3);
// What may pass by, from `around.hlsl`.
Texture2D<float4> AroundFirst : register(t4);
Texture2D<float4> AroundSecond : register(t5);
Texture2D<float4> Camera : register(t6);
RWTexture2D<unorm float4> Settled : register(u0);
// Marks the groups where a pixel stands still or something else passes it.
RWTexture2D<unorm float4> Special : register(u1);

// Who is asked: those right next to it and some further off.
static const int2 ASKED[13] = {
    int2(0, 0), int2(-1, -1), int2(0, -1), int2(1, -1), int2(-1, 0), int2(1, 0), int2(-1, 1), int2(0, 1), int2(1, 1),
    int2(-3, 0), int2(3, 0), int2(0, -3), int2(0, 3)
};

// The place that the first of the four around a pixel has.
int2 first_of(int2 p) {
    return int2(floor((float2(p) + 0.5) / Scale - 0.5));
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 size = Target, p = int2(id.xy);
    if (any(p >= size)) return;
    float4 own = Places.Load(int3(p, 0));
    // Nearly everywhere nobody has anything to say. Nine looks at four pixels
    // each tell.
    float anyone = 0.0, close = 0.0;
    int i, k;
    [unroll] for (i = 0; i < 9; i++) {
        int2 o = int2(uint(i) % 3, uint(i) / 3) * 2 - 1;
        float4 four = Places.GatherAlpha(Between, float2(p + o) / size);
        float most = max(max(four.x, four.y), max(four.z, four.w));
        anyone = max(anyone, most);
        if (all(o < 2)) close = max(close, most);
    }
    float4 settled = float4(own.xyz, 0.0);
    // Whether there is more than one way to choose from.
    bool several = Kind.Load(int3(p / GROUP, 0)).x > 6.0;
    int2 level = size_of(Ways), first = first_of(p);
    [branch] if (anyone > 0.5 || several && close > 0.0) {
        float3 here = Picture.Load(int3(p, 0)).rgb;
        // And what is hidden for those that stand still.
        float all_weight = 0.0;
        float3 still = 0.0;
        bool edge = false;
        float4 ways[4] = { (float4)0.0, (float4)0.0, (float4)0.0, (float4)0.0 };
        // How much speaks against each of them, and what is hidden for those that
        // go that way.
        float against[4] = { 0.0, 0.0, 0.0, 0.0 };
        float3 hidden[4] = { (float3)0.0, (float3)0.0, (float3)0.0, (float3)0.0 };
        [branch] if (several) {
            [unroll] for (k = 0; k < 4; k++) ways[k] = at(Ways, first + int2(k & 1, k >> 1), level);
        }
        [loop] for (i = 0; i < 13; i++) {
            int2 q = clamp(p + ASKED[i], int2(0, 0), size - 1);
            float4 says = Places.Load(int3(q, 0));
            float weight = exp(-10.0 * dot(abs(Picture.Load(int3(q, 0)).rgb - here), 1.0));
            all_weight += weight;
            edge = edge || (says.w > 0.5 && i < 9);
            [branch] if (says.w > 0.5) {
                still += weight * float3(says.yz, 1.0);
            } else if (several) {
                int place = int(says.x * 255.0 + 0.5);
                float4 way = at(Ways, first_of(q) + int2(place & 1, (place >> 1) & 1), level);
                if (length(way) < 0.5) still += weight * float3(says.yz, 1.0);
                [unroll] for (k = 0; k < 4; k++) {
                    float off = length(way - ways[k]);
                    against[k] += weight * min(off, 12.0);
                    hidden[k] += weight * (1.0 - smoothstep(4.0, 12.0, off)) * float3(says.yz, 1.0);
                }
            }
        }
        if (several) {
            int place = int(own.x * 255.0 + 0.5), best = place & 3;
            [unroll] for (k = 0; k < 4; k++) if (against[k] < against[best] - 0.05 * all_weight) best = k;
            settled.x = (best + (place & 8)) / 255.0;
            settled.yz = hidden[best].xy / max(hidden[best].z, 0.001);
        }
        // 4 is no place at all, and 8 more for what is next to it.
        if (edge && settled.x < 7.5 / 255.0) settled.x += 8.0 / 255.0;
        if (still.z > 0.7 * all_weight) settled = float4(4.0 / 255.0, still.xy / still.z, 1.0);
    }
    // Only what goes another way can pass it, and nothing passes in front of what
    // is in front of the scenery.
    [branch] if (max(settled.y, settled.z) > 0.05) {
        int place = int(settled.x * 255.0 + 0.5);
        float4 way = (place & 4) ? 0.0 : at(Ways, first + int2(place & 1, (place >> 1) & 1), level);
        Others others = passes_by(AroundFirst, AroundSecond, Camera, p, way, 0.0);
        float4 one = others.all[0].way, two = others.all[1].way;
        float after = min(together(way, one, 1.0, 0.15), together(way, two, 1.0, 0.15));
        float before = min(together(way, one, -1.0, 0.15), together(way, two, -1.0, 0.15));
        settled.yz *= (1.0 - float2(after, before)) * (1.0 - others.own_front);
    }
    if (max(settled.y, settled.z) <= 0.05) settled.yz = 0.0;
    Settled[id.xy] = settled;
    if (max(settled.w, max(settled.y, settled.z)) > 0.0) Special[id.xy / GROUP] = 1.0;
}
