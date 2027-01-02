// Takes over a neighbour's vector where that fits about as well: things move as
// a whole.

Texture2D<float4> Found : register(t2);
RWTexture2D<float4> Agreed : register(u0);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 grid = Target;
    if (any(int2(id.xy) >= grid)) return;
    int2 size = Source, corner = int2(id.xy) * BLOCK - 2;
    float2 near[9];
    int i, k;
    [unroll] for (i = 0; i < 9; i++) near[i] = at(Found, int2(id.xy) + int2(i % 3, i / 3) - 1, grid).xy;
    Patch patch = patch_at(corner, size);
    float3 best = float3(near[4], 1e9);
    [loop] for (k = 0; k < 9; k++) {
        float2 one = at(Found, int2(id.xy) + int2(uint(k) % 3, uint(k) / 3) - 1, grid).xy;
        bool again = false;
        float alone = 0.0;
        [unroll] for (i = 0; i < 9; i++) {
            again = again || (i < k && all(near[i] == one));
            alone += min(length(near[i] - one), 4.0);
        }
        if (again) continue;
        float cost = differs(patch, corner + int2(one), size) + 0.0012 * alone;
        if (cost < best.z) best = float3(one, cost);
    }
    Agreed[id.xy] = float4(best, Found.Load(int3(id.xy, 0)).w);
}
