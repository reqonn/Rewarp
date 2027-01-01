// What one more picture gives to the exposure. Without one so far, `Sum` reads
// as black.

Texture2D<float4> Exposed : register(t0);
Texture2D<float4> Sum : register(t1);
RWTexture2D<float4> Next : register(u0);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(int2(id.xy) >= size_of(Next))) return;
    Next[id.xy] = Exposed.Load(int3(id.xy, 0)) * Share + Sum.Load(int3(id.xy, 0));
}
