// Turns the light of an exposure into a picture.

#ifndef ALONE
// The sum of several.
Texture2D<float4> Exposed : register(t0);

float4 softened(int2 p) {
    return Exposed.Load(int3(p, 0));
}
#endif
RWTexture2D<unorm float4> Picture : register(u0);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(int2(id.xy) >= Target)) return;
    float4 light = softened(int2(id.xy));
    Picture[id.xy] = float4(sqrt(light.rgb / max(light.a, 0.001)), 1.0);
}
