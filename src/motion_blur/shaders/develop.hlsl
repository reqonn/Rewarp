// Turns the light of several exposures into a picture.

Texture2D<float4> Exposed : register(t0);
RWTexture2D<unorm float4> Picture : register(u0);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(int2(id.xy) >= Target)) return;
    Picture[id.xy] = float4(sqrt(Exposed.Load(int3(id.xy, 0)).rgb), 1.0);
}
