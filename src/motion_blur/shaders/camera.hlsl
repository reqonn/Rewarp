// How the camera turned: one smooth bend of the whole picture that most of the
// blocks go along with. It tells where things go that are next to something
// else, or hidden behind it in one of the two pictures.
//
// With x and y from the middle, in halves of the width, a camera that turns sees
// everything go by
//   sideways  a + c x x + d x y + zoom x + roll y
//   down      b + d y y + c x y + zoom y - roll x
// where c is as much of a as d is of b, which depends on how much the camera sees.

Texture2D<float4> Found : register(t0);
// The bend to start from: what most of the picture votes for, or that of the level
// before.
Texture2D<float4> Rough : register(t1);
RWTexture2D<float4> Bend : register(u0);

// Places that are looked at.
static const int2 PLACES = int2(32, 18);
// As much of a and b are c and d about, in games.
static const float USUAL = 1.0;

// Of every row of places: the upper half of the table that says how the six
// unknowns a, b, c, d, zoom and roll go together, and then that with the ways.
groupshared float sums[PLACES.y][27];
groupshared float unknown[6];
groupshared float2 bend[6];

int entry(int r, int c) {
    return r <= c ? r * 6 - r * (r - 1) / 2 + c - r : c * 6 - c * (c - 1) / 2 + r - c;
}

// The bend that is the least away from all of them: takes each unknown out of
// all the other rows of the table.
void solve(float high) {
    float all[27], table[36], to[6];
    int i, r, c;
    [loop] for (i = 0; i < 27; i++) {
        all[i] = 0.0;
        [loop] for (r = 0; r < PLACES.y; r++) all[i] += sums[r][i];
    }
    [loop] for (r = 0; r < 6; r++) {
        to[r] = all[21 + r];
        [loop] for (c = 0; c < 6; c++) table[r * 6 + c] = all[entry(r, c)];
    }
    // Nothing wild where few say anything.
    [loop] for (i = 0; i < 2; i++) {
        table[i * 7] += 0.01 + USUAL * USUAL;
        table[(i + 2) * 7] += 1.0;
        table[i * 6 + i + 2] -= USUAL;
        table[(i + 2) * 6 + i] -= USUAL;
        table[(i + 4) * 7] += 2.0;
    }
    [loop] for (int k = 0; k < 6; k++) {
        [loop] for (r = 0; r < 6; r++) {
            float share = r == k ? 0.0 : table[r * 6 + k] / max(table[k * 7], 1e-6);
            [loop] for (c = 0; c < 6; c++) table[r * 6 + c] -= share * table[k * 6 + c];
            to[r] -= share * to[k];
        }
    }
    [loop] for (i = 0; i < 6; i++) unknown[i] = to[i] / max(table[i * 7], 1e-6);
    // In the order of `bend.hlsl`, where y goes from edge to edge.
    bend[0] = float2(unknown[0], unknown[1]);
    bend[1] = float2(unknown[4], -unknown[5]);
    bend[2] = float2(unknown[5], unknown[4]) * high;
    bend[3] = float2(unknown[2], 0.0);
    bend[4] = float2(unknown[3], unknown[2]) * high;
    bend[5] = float2(0.0, unknown[3]) * high * high;
}

[numthreads(PLACES.y, 1, 1)]
void main(uint row : SV_GroupIndex) {
    int2 grid = Source, places = min(grid, PLACES);
    float high = float(grid.y) / grid.x;
    int i, k;
    if (row == 0) [loop] for (i = 0; i < 6; i++) bend[i] = Rough.Load(int3(i, 0, 0)).xy * float(Below);
    GroupMemoryBarrierWithGroupSync();
    [loop] for (int round = 0; round < Most; round++) {
        float sum[27];
        [unroll] for (i = 0; i < 27; i++) sum[i] = 0.0;
        [loop] for (int x = 0; x < (int(row) < places.y ? places.x : 0); x++) {
            int2 block = int2((float2(x, row) + 0.5) / places * grid);
            float2 share = (float2(block) + 0.5) / grid;
            float terms[6];
            bend_terms(share, terms);
            float4 found = Found.Load(int3(block, 0));
            float2 way = found.xy, expected = 0.0;
            [unroll] for (i = 0; i < 6; i++) expected += bend[i] * terms[i];
            // At first roughly, then only what goes along closely.
            float slack = 1.0 + length(expected) * Share / float(1 << round);
            float2 off = (way - expected) / slack;
            float weight = 1.0 / (1.0 + dot(off, off));
            weight *= weight * (Below == 1 ? 0.05 + found.w : 1.0);
            float2 a = (share * 2.0 - 1.0) * float2(1.0, high);
            // How much of each unknown is in the way of this place.
            float2 parts[6] = { float2(1.0, 0.0), float2(0.0, 1.0), a.x * a, a.y * a, a, float2(a.y, -a.x) };
            int n = 0;
            [unroll] for (i = 0; i < 6; i++) {
                [unroll] for (k = i; k < 6; k++) sum[n++] += weight * dot(parts[i], parts[k]);
                sum[21 + i] += weight * dot(parts[i], way);
            }
        }
        [unroll] for (i = 0; i < 27; i++) sums[row][i] = sum[i];
        GroupMemoryBarrierWithGroupSync();
        if (row == 0) solve(high);
        GroupMemoryBarrierWithGroupSync();
    }
    if (row == 0) [loop] for (i = 0; i < 6; i++) Bend[uint2(i, 0)] = float4(bend[i], 0.0, 0.0);
}
