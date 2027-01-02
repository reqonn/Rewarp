// The picture as it is compared: brightness and colour, no larger than needed.

Texture2D<float4> Picture : register(t0);
RWTexture2D<unorm float4> Level : register(u0);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 corner = int2(id.xy) * Scale;
    if (any(int2(id.xy) >= Target)) return;
    float3 c = 0.0;
    if (Scale == 1) {
        c = Picture.Load(int3(corner, 0)).rgb;
    } else {
        // In the corner between four pixels all of them count the same.
        [loop] for (int y = 1; y < Scale; y += 2)
            [loop] for (int x = 1; x < Scale; x += 2)
                c += Picture.SampleLevel(Between, float2(corner + int2(x, y)) / Source, 0).rgb;
        c *= 4.0 / (Scale * Scale);
    }
    float light = dot(c, LIGHT);
    Level[id.xy] = float4(light, (c.b - light) * 0.5389 + 0.5, (c.r - light) * 0.635 + 0.5, 1.0);
}
