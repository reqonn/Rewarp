// The next smaller level.

Texture2D<float4> Large : register(t0);
RWTexture2D<unorm float4> Level : register(u0);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint w, h;
    Level.GetDimensions(w, h);
    if (any(id.xy >= uint2(w, h))) return;
    // Four samples between the pixels count 4 x 4 of them, the middle most.
    float2 size = size_of(Large);
    float2 a = (float2(id.xy) * 2.0 + 0.25) / size, b = (float2(id.xy) * 2.0 + 1.75) / size;
    float4 sum = Large.SampleLevel(Between, a, 0) + Large.SampleLevel(Between, float2(b.x, a.y), 0);
    sum += Large.SampleLevel(Between, float2(a.x, b.y), 0) + Large.SampleLevel(Between, b, 0);
    Level[id.xy] = sum * 0.25;
}
