// Takes over a neighbour's vector where that fits about as well: things move as
// a whole.

Texture2D<float4> Found : register(t2);
RWTexture2D<float4> Agreed : register(u0);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 grid = size_of(Agreed);
    if (any(int2(id.xy) >= grid)) return;
    int2 size = size_of(Now), corner = int2(id.xy) * BLOCK - 2;
    Patch patch;
    take(corner, size, patch);
    float2 near[9];
    [loop] for (int i = 0; i < 9; i++) near[i] = at(Found, int2(id.xy) + int2(i % 3, i / 3) - 1, grid).xy;
    float3 best = float3(near[4], 1e9);
    [loop] for (int k = 0; k < 9; k++) {
        bool again = false;
        float alone = 0.0;
        [loop] for (int j = 0; j < 9; j++) {
            again = again || (j < k && all(near[j] == near[k]));
            alone += min(length(near[j] - near[k]), 4.0);
        }
        if (again) continue;
        float cost = differs(patch, corner + int2(near[k]), size) + 0.0012 * alone;
        if (cost < best.z) best = float3(near[k], cost);
    }
    Agreed[id.xy] = float4(best, 0.0);
}
