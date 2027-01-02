// What one more picture gives to the exposure. Without one so far, `Sum` reads
// as black.

// The light, and how much of it there is.
Texture2D<float4> Sum : register(t3);
// For each pair of pictures between the one in the middle and this one, whether
// they belong together. `Below` says how many there are.
Texture2D<float4> Judged[6] : register(t4);
RWTexture2D<float4> Next : register(u0);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(int2(id.xy) >= Target)) return;
    float share = Share;
    [unroll] for (int i = 0; i < 6; i++) {
        if (i < Below) share *= Judged[i].Load(int3(0, 0, 0)).x;
    }
    Next[id.xy] = softened(int2(id.xy)) * share + Sum.Load(int3(id.xy, 0));
}
