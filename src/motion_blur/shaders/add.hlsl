// What one more picture gives to the exposure. Without one so far, `Sum` reads
// as black.

Texture2D<float4> Exposed : register(t0);
// The light, and how much of it there is.
Texture2D<float4> Sum : register(t1);
// For each pair of pictures between the one in the middle and this one, whether
// they belong together. `Below` says how many there are.
Texture2D<float4> Judged[6] : register(t2);
RWTexture2D<float4> Next : register(u0);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(int2(id.xy) >= Target)) return;
    float share = Share;
    [unroll] for (int i = 0; i < 6; i++) {
        if (i < Below) share *= Judged[i].Load(int3(0, 0, 0)).x;
    }
    float4 light = Exposed.Load(int3(id.xy, 0));
    Next[id.xy] = float4(light.rgb * light.a, light.a) * share + Sum.Load(int3(id.xy, 0));
}
