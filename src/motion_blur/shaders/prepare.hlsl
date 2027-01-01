// The picture as it is compared: brightness and colour, no larger than needed.

Texture2D<float4> Picture : register(t0);
RWTexture2D<unorm float4> Level : register(u0);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint w, h;
    Level.GetDimensions(w, h);
    if (any(id.xy >= uint2(w, h))) return;
    int2 size = size_of(Picture);
    float3 sum = 0.0;
    [loop] for (int y = 0; y < Scale; y++)
        [loop] for (int x = 0; x < Scale; x++)
            sum += at(Picture, int2(id.xy) * Scale + int2(x, y), size).rgb;
    float3 c = sum / (Scale * Scale);
    float light = dot(c, LIGHT);
    Level[id.xy] = float4(light, (c.b - light) * 0.5389 + 0.5, (c.r - light) * 0.635 + 0.5, 1.0);
}
