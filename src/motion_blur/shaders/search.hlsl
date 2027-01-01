// The first rough vectors: every step is tried on the smallest level. All the
// threads of a group work on one block.

Texture2D<float4> Now : register(t0);
Texture2D<float4> Then : register(t1);
// How most of the picture goes.
Texture2D<float4> Common : register(t2);
RWTexture2D<float4> Found : register(u0);

groupshared float3 patch[64];
groupshared float3 best[64];
// The costs of all steps.
groupshared float all_costs[64];

// As in `compare.hlsl`, but with every pixel, or those of every second row:
// there are few blocks, and everything else starts from them.
float differs(int2 corner, int2 size) {
    float sum = 0.0, drift = 0.0, seen = 0.0;
    [loop] for (int y = 0; y < 8; y += Below) {
        [unroll] for (int x = 0; x < 8; x++) {
            int2 p = corner + int2(x, y);
            float there = all(uint2(p) < uint2(size)) ? 1.0 : 0.0;
            float3 d = (patch[y * 8 + x] - Then.Load(int3(p, 0)).xyz) * there;
            d.x = clamp(d.x, -0.3, 0.3);
            sum += abs(d.x) + 0.5 * (abs(d.y) + abs(d.z));
            drift += d.x;
            seen += there;
        }
    }
    float most = 64.0 / Below;
    if (seen < most * 0.3) return 0.5;
    return (sum - 0.7 * abs(drift)) / seen + (1.0 - seen / most) * 0.05;
}

[numthreads(64, 1, 1)]
void main(uint3 block : SV_GroupID, uint thread : SV_GroupIndex) {
    int2 size = Source, corner = int2(block.xy) * BLOCK - 2;
    patch[thread] = at(Now, corner + int2(thread & 7, thread >> 3), size).xyz;
    GroupMemoryBarrierWithGroupSync();

    float2 common = bent(Common, (float2(block.xy) + 0.5) / Target);
    uint across = uint(Reach.x * 2 + 1), steps = across * uint(Reach.y * 2 + 1);
    float3 own = float3(0.0, 0.0, 1e9);
    float costs = 0.0;
    [loop] for (uint i = thread; i < steps; i += 64) {
        int2 by = int2(i % across, i / across) - Reach;
        float cost = differs(corner + by, size) + 0.0015 * min(length(by - common), 12.0);
        costs += cost;
        if (cost < own.z) own = float3(by, cost);
    }
    best[thread] = own;
    all_costs[thread] = costs;
    GroupMemoryBarrierWithGroupSync();

    if (thread != 0) return;
    [loop] for (int k = 1; k < 64; k++) {
        if (best[k].z < own.z) own = best[k];
        costs += all_costs[k];
    }
    // How clear it is: nothing else fits nearly as well.
    Found[block.xy] = float4(own, smoothstep(0.03, 0.09, costs / steps - own.z * 1.5));
}
