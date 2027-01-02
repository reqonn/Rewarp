// How well the whole picture fits after each possible step: mostly the camera
// moves, and with it everything at once.

Texture2D<float4> Now : register(t0);
Texture2D<float4> Then : register(t1);
RWTexture2D<float4> Steps : register(u0);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(int2(id.xy) >= Target)) return;
    int2 size = Source, by = int2(id.xy) - Reach;
    int2 from = max(int2(0, 0), -by), to = min(size, size - by);
    float sum = 0.0, seen = 0.0;
    // Every second pixel tells enough, like the black fields of a chess board.
    [loop] for (int y = from.y; y < to.y; y++)
        [loop] for (int x = from.x + ((from.x + y) & 1); x < to.x; x += 8) {
            [unroll] for (int i = 0; i < 8; i += 2) {
                float there = x + i < to.x ? 1.0 : 0.0;
                float3 d = Now.Load(int3(x + i, y, 0)).xyz - Then.Load(int3(x + i + by.x, y + by.y, 0)).xyz;
                sum += min(abs(d.x) + 0.5 * (abs(d.y) + abs(d.z)), 0.15) * there;
                seen += there;
            }
        }
    Steps[id.xy] = float4(by, seen > 0.0 ? sum / seen : 1.0, 0.0);
}
