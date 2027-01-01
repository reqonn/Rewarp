// The fastest thing in every tile of 16 x 16.

Texture2D<float4> Ways : register(t0);
RWTexture2D<float4> Tiles : register(u0);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(int2(id.xy) >= size_of(Tiles))) return;
    int2 size = size_of(Ways);
    float4 best = 0.0;
    float most = 0.0;
    [loop] for (int i = 0; i < 64; i++) {
        float4 w = at(Ways, int2(id.xy) * 16 + int2(i & 7, i >> 3) * 2, size);
        float far = dot(w, w);
        if (far > most) {
            most = far;
            best = w;
        }
    }
    Tiles[id.xy] = best;
}
