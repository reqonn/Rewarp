// Vectors of a level, starting from those of the next smaller one.

Texture2D<float4> Rough : register(t2);
// How the camera turned, as far as the smaller level tells.
Texture2D<float4> Bend : register(t3);
RWTexture2D<float4> Found : register(u0);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(int2(id.xy) >= size_of(Found))) return;
    int2 size = size_of(Now), rough = size_of(Rough), corner = int2(id.xy) * BLOCK - 2;
    Patch patch;
    take(corner, size, patch);
    int2 own = int2(id.xy) / 2;
    float2 expected = at(Rough, own, rough).xy * 2.0;

    int2 tried[11];
    int count = 0;
    [loop] for (int i = 0; i < 9; i++)
        tried[count++] = int2(round(at(Rough, own + int2(i % 3, i / 3) - 1, rough).xy * 2.0));
    tried[count++] = int2(0, 0);
    tried[count++] = int2(round(bent(Bend, (float2(id.xy) + 0.5) / size_of(Found)) * 2.0));

    float3 best = float3(0.0, 0.0, 1e9);
    [loop] for (int k = 0; k < count; k++) {
        bool again = false;
        [loop] for (int j = 0; j < k; j++) again = again || all(tried[j] == tried[k]);
        if (again) continue;
        float cost = differs(patch, corner + tried[k], size) + 0.001 * min(length(tried[k] - expected), 12.0);
        if (cost < best.z) best = float3(tried[k], cost);
    }
    // Downhill from there.
    [loop] for (int step = 0; step < 3; step++) {
        float3 middle = best;
        [loop] for (int n = 0; n < 9; n++) {
            if (n == 4) continue;
            int2 by = int2(middle.xy) + int2(n % 3, n / 3) - 1;
            float cost = differs(patch, corner + by, size) + 0.001 * min(length(by - expected), 12.0);
            if (cost < best.z) best = float3(by, cost);
        }
        if (all(best.xy == middle.xy)) break;
    }
    Found[id.xy] = float4(best, 0.0);
}
