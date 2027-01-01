// The first rough vectors: every step is tried on the smallest level. All the
// threads of a group work on one block.

Texture2D<float4> Now : register(t0);
Texture2D<float4> Then : register(t1);
Texture2D<float4> Common : register(t2);
RWTexture2D<float4> Found : register(u0);

groupshared float3 patch[64];
groupshared float3 best[64];

float differs(int2 corner, int2 size) {
    float sum = 0.0, drift = 0.0, seen = 0.0;
    [loop] for (int i = 0; i < 64; i++) {
        int2 p = corner + int2(i & 7, i >> 3);
        float there = all(p >= 0) && all(p < size) ? 1.0 : 0.0;
        float3 d = (patch[i] - at(Then, p, size).xyz) * there;
        sum += min(abs(d.x), 0.3) + 0.5 * (abs(d.y) + abs(d.z));
        drift += d.x;
        seen += there;
    }
    if (seen < 20.0) return 0.5;
    return (sum - 0.7 * abs(drift)) / seen + (64.0 - seen) * 0.0008;
}

[numthreads(64, 1, 1)]
void main(uint3 block : SV_GroupID, uint thread : SV_GroupIndex) {
    int2 size = size_of(Now), corner = int2(block.xy) * BLOCK - 2;
    patch[thread] = at(Now, corner + int2(thread & 7, thread >> 3), size).xyz;
    GroupMemoryBarrierWithGroupSync();

    float2 common = Common.Load(int3(0, 0, 0)).xy;
    uint across = uint(Reach.x * 2 + 1), steps = across * uint(Reach.y * 2 + 1);
    float3 own = float3(0.0, 0.0, 1e9);
    [loop] for (uint i = thread; i < steps; i += 64) {
        int2 by = int2(i % across, i / across) - Reach;
        float cost = differs(corner + by, size) + 0.0015 * min(length(by - common), 12.0);
        if (cost < own.z) own = float3(by, cost);
    }
    best[thread] = own;
    GroupMemoryBarrierWithGroupSync();

    if (thread != 0) return;
    [loop] for (int k = 1; k < 64; k++) if (best[k].z < own.z) own = best[k];
    Found[block.xy] = float4(own, 0.0);
}
