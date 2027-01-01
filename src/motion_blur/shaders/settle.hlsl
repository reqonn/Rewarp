// Lets a pixel stand still if those around it that look alike say so as well:
// one alone may only look that way by chance.

Texture2D<float4> Places : register(t0);
Texture2D<float4> Picture : register(t1);
RWTexture2D<unorm float4> Settled : register(u0);
// Marks the groups where a pixel stands still or something else passes it.
RWTexture2D<unorm float4> Special : register(u1);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 size = Target, p = int2(id.xy);
    if (any(p >= size)) return;
    float4 own = Places.Load(int3(p, 0));
    // Nearly everywhere nobody says so. Nine looks at four pixels each tell.
    float anyone = 0.0;
    int i;
    [unroll] for (i = 0; i < 9; i++) {
        float4 four = Places.GatherAlpha(Between, float2(p + int2(uint(i) % 3, uint(i) / 3) * 2 - 1) / size);
        anyone = max(anyone, max(max(four.x, four.y), max(four.z, four.w)));
    }
    float still = 0.0, all_weight = 1.0;
    bool edge = false;
    [branch] if (anyone > 0.0) {
        float3 here = Picture.Load(int3(p, 0)).rgb;
        all_weight = 0.0;
        [loop] for (i = 0; i < 25; i++) {
            int2 q = p + int2(uint(i) % 5, uint(i) / 5) - 2;
            float weight = exp(-10.0 * dot(abs(at(Picture, q, size).rgb - here), 1.0));
            float says = at(Places, q, size).w;
            still += weight * says;
            all_weight += weight;
            edge = edge || (says > 0.5 && all(abs(q - p) <= 1));
        }
    }
    // 4 is no place at all, and 8 more for what is next to it.
    float4 settled = float4(own.xyz, 0.0);
    if (edge && own.x < 7.5 / 255.0) settled.x += 8.0 / 255.0;
    if (still > 0.45 * all_weight) settled = float4(4.0 / 255.0, 0.0, 0.0, 1.0);
    Settled[id.xy] = settled;
    if (max(settled.w, max(settled.y, settled.z)) > 0.0) Special[id.xy / GROUP] = 1.0;
}
