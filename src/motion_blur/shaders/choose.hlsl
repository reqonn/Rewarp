// The step that fits the whole picture best.

Texture2D<float4> Steps : register(t0);
RWTexture2D<float4> Best : register(u0);

[numthreads(1, 1, 1)]
void main() {
    int2 size = size_of(Steps);
    float3 best = float3(0.0, 0.0, 1e9);
    [loop] for (int y = 0; y < size.y; y++)
        [loop] for (int x = 0; x < size.x; x++) {
            float3 s = Steps.Load(int3(x, y, 0)).xyz;
            // Standing still wins a tie, and so does the shorter way.
            s.z += 0.0002 * length(s.xy);
            if (s.z < best.z) best = s;
        }
    Best[uint2(0, 0)] = float4(best, 0.0);
}
