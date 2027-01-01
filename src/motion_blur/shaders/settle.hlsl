// Lets a pixel stand still if those around it that look alike say so as well:
// one alone may only look that way by chance.

Texture2D<float4> Places : register(t0);
Texture2D<float4> Picture : register(t1);
RWTexture2D<unorm float4> Settled : register(u0);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 size = size_of(Picture), p = int2(id.xy);
    if (any(p >= size)) return;
    float4 own = Places.Load(int3(p, 0));
    float3 here = Picture.Load(int3(p, 0)).rgb;
    float still = 0.0, all_weight = 0.0;
    [loop] for (int i = 0; i < 25; i++) {
        int2 q = p + int2(i % 5, i / 5) - 2;
        float weight = exp(-10.0 * dot(abs(at(Picture, q, size).rgb - here), 1.0));
        still += weight * at(Places, q, size).w;
        all_weight += weight;
    }
    // 4 is no place at all.
    Settled[id.xy] = still > 0.45 * all_weight ? float4(4.0 / 255.0, 0.0, 0.0, 1.0) : float4(own.xyz, 0.0);
}
