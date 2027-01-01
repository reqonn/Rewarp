// The fastest thing in a tile and those next to it.

Texture2D<float4> Tiles : register(t0);
RWTexture2D<float4> Around : register(u0);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 size = size_of(Around);
    if (any(int2(id.xy) >= size)) return;
    float4 best = 0.0;
    float most = 0.0;
    [loop] for (int i = 0; i < 9; i++) {
        float4 w = at(Tiles, int2(id.xy) + int2(i % 3, i / 3) - 1, size);
        float far = dot(w, w);
        if (far > most) {
            most = far;
            best = w;
        }
    }
    Around[id.xy] = best;
}
