// The step that fits the whole picture best, as a bend that is the same everywhere.

Texture2D<float4> Steps : register(t0);
RWTexture2D<float4> Best : register(u0);

groupshared float3 best[64];

[numthreads(64, 1, 1)]
void main(uint thread : SV_GroupIndex) {
    uint2 size = uint2(Source);
    float3 own = float3(0.0, 0.0, 1e9);
    [loop] for (uint i = thread; i < size.x * size.y; i += 64) {
        float3 s = Steps.Load(int3(i % size.x, i / size.x, 0)).xyz;
        // Standing still wins a tie, and so does the shorter way.
        s.z += 0.0002 * length(s.xy);
        if (s.z < own.z) own = s;
    }
    best[thread] = own;
    GroupMemoryBarrierWithGroupSync();
    if (thread != 0) return;
    [loop] for (int k = 1; k < 64; k++) if (best[k].z < own.z) own = best[k];
    [unroll] for (int i = 0; i < 6; i++) Best[uint2(i, 0)] = i == 0 ? float4(own, 0.0) : 0.0;
}
