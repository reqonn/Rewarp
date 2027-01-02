// How most of the picture goes: every block proposes its own way, and those whose
// way is clear say how close they are to it. An even wall goes along with
// anything, so it says nothing. Those of the way back have a say as well, as it is
// the same way turned round.

Texture2D<float4> There : register(t0);
Texture2D<float4> Back : register(t1);
// As `bend.hlsl` has it.
RWTexture2D<float4> BestThere : register(u0);
RWTexture2D<float4> BestBack : register(u1);

// How much faster things go towards the edges: not at all, and as in games. See
// `camera.hlsl`.
static const float FASTER[2] = { 0.0, 1.2 };

// As many proposals are looked at together: nearly always all of them.
static const uint THREADS = 512;

// The way in the middle of the picture, how much speaks for it, and how much
// faster the edges are.
groupshared float4 best[THREADS];

// Where a block is, from the middle in halves of the width.
float2 place(uint i, uint2 grid) {
    return ((float2(i % grid.x, i / grid.x) + 0.5) * 2.0 - float2(grid)) / grid.x;
}

// The way at a place when that in the middle is known, and the other way round.
float2 out_there(float2 middle, float2 a, float faster) {
    return middle + faster * dot(a, middle) * a;
}

float2 in_the_middle(float2 way, float2 a, float faster) {
    return way - faster * dot(a, way) * a / (1.0 + faster * dot(a, a));
}

// The way of a block; those of the way back come after the others.
float4 found(uint i, uint2 grid) {
    uint count = grid.x * grid.y, n = i % count;
    int3 p = int3(n % grid.x, n / grid.x, 0);
    return i < count ? There.Load(p) : Back.Load(p) * float4(-1.0, -1.0, 1.0, 1.0);
}

void tell(uint i, float2 way) {
    BestThere[uint2(i, 0)] = float4(way, 0.0, 0.0);
    BestBack[uint2(i, 0)] = float4(-way, 0.0, 0.0);
}

[numthreads(THREADS, 1, 1)]
void main(uint thread : SV_GroupIndex) {
    uint2 grid = uint2(Source);
    uint count = grid.x * grid.y * 2, i, k;
    float4 own = 0.0;
    [loop] for (i = thread; i < count; i += THREADS) {
        float4 one = found(i, grid);
        if (one.w <= 0.0) continue;
        [loop] for (int n = 0; n < 2; n++) {
            float2 middle = in_the_middle(one.xy, place(i % (count / 2), grid), FASTER[n]);
            float sum = 0.0;
            [loop] for (k = 0; k < count; k++) {
                float4 other = found(k, grid);
                float2 way = out_there(middle, place(k % (count / 2), grid), FASTER[n]);
                float2 off = (other.xy - way) / (1.0 + 0.1 * length(way));
                // The map, the score and the weapon stand still while the camera
                // turns, so that says less.
                sum += other.w / (1.0 + dot(off, off) * dot(off, off)) * (all(other.xy == 0.0) ? 0.3 : 1.0);
            }
            if (sum > own.z) own = float4(middle, sum, FASTER[n]);
        }
    }
    best[thread] = own;
    GroupMemoryBarrierWithGroupSync();
    if (thread != 0) return;
    [loop] for (k = 1; k < min(count, THREADS); k++) if (best[k].z > own.z) own = best[k];
    float2 faster = own.xy * own.w;
    float high = float(grid.y) / grid.x;
    tell(0, own.xy);
    tell(1, 0.0);
    tell(2, 0.0);
    tell(3, float2(faster.x, 0.0));
    tell(4, float2(faster.y, faster.x) * high);
    tell(5, float2(0.0, faster.y) * high * high);
}
