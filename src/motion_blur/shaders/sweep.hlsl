// How well the whole picture fits after each possible step: mostly the camera
// moves, and with it everything at once.

Texture2D<float4> Now : register(t0);
Texture2D<float4> Then : register(t1);
RWTexture2D<float4> Steps : register(u0);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 all_steps = size_of(Steps);
    if (any(int2(id.xy) >= all_steps)) return;
    int2 size = size_of(Now), by = int2(id.xy) - Reach;
    int2 from = max(int2(0, 0), -by), to = min(size, size - by);
    float sum = 0.0, seen = 0.0;
    [loop] for (int y = from.y; y < to.y; y++)
        [loop] for (int x = from.x; x < to.x; x++) {
            float3 d = Now.Load(int3(x, y, 0)).xyz - Then.Load(int3(x + by.x, y + by.y, 0)).xyz;
            sum += min(abs(d.x) + 0.5 * (abs(d.y) + abs(d.z)), 0.15);
            seen += 1.0;
        }
    Steps[id.xy] = float4(by, seen > 0.0 ? sum / seen : 1.0, 0.0);
}
