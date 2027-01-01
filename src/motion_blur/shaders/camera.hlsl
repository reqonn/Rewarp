// How the camera turned: one smooth bend of the whole picture that most of the
// blocks go along with. It tells where things go that are next to something
// else, or hidden behind it in one of the two pictures.

Texture2D<float4> Found : register(t0);
// The step that fits best on the whole, or the bend of the level before.
Texture2D<float4> Rough : register(t1);
RWTexture2D<float4> Bend : register(u0);

// Places that are looked at.
static const int2 PLACES = int2(32, 18);
// How often x and y are in each of the terms of `bend.hlsl`.
static const int2 POWERS[6] = { int2(0, 0), int2(1, 0), int2(0, 1), int2(2, 0), int2(1, 1), int2(0, 2) };

// Of every row of places: the sums of 1, x, y, xx, xy, yy, xxx and so on up to
// yyyy, then those of the terms with the ways.
groupshared float4 sums[PLACES.y][7];
groupshared float2 bend[6];

// The bend that is the least away from all of them: takes each unknown out of
// all the other rows of the table.
void solve() {
    float4 all[7];
    float table[36];
    float2 to[6];
    int i, r, c;
    [loop] for (i = 0; i < 7; i++) {
        all[i] = 0.0;
        [loop] for (r = 0; r < PLACES.y; r++) all[i] += sums[r][i];
    }
    [loop] for (i = 0; i < 36; i++) {
        int2 both = POWERS[uint(i) / 6] + POWERS[uint(i) % 6];
        uint of = both.x + both.y, n = of * (of + 1) / 2 + both.y;
        table[i] = all[n >> 2][n & 3];
    }
    [loop] for (i = 0; i < 6; i++) {
        // Nothing wild where few say anything.
        table[i * 7] += i == 0 ? 0.01 : i < 3 ? 0.5 : 2.0;
        to[i] = i < 4 ? float2(all[4][i & 3], all[5][i & 3]) : float2(all[6][i & 1], all[6][(i & 1) + 2]);
    }
    [loop] for (int k = 0; k < 6; k++) {
        [loop] for (r = 0; r < 6; r++) {
            float share = r == k ? 0.0 : table[r * 6 + k] / max(table[k * 7], 1e-6);
            [loop] for (c = 0; c < 6; c++) table[r * 6 + c] -= share * table[k * 6 + c];
            to[r] -= share * to[k];
        }
    }
    [loop] for (i = 0; i < 6; i++) bend[i] = to[i] / max(table[i * 7], 1e-6);
}

[numthreads(PLACES.y, 1, 1)]
void main(uint row : SV_GroupIndex) {
    int2 grid = size_of(Found), places = min(grid, PLACES);
    int i;
    if (row == 0) [loop] for (i = 0; i < 6; i++) bend[i] = Rough.Load(int3(i, 0, 0)).xy * float(Below);
    GroupMemoryBarrierWithGroupSync();
    [loop] for (int round = 0; round < Most; round++) {
        float4 a = 0.0, b = 0.0, c = 0.0, d = 0.0, e = 0.0, f = 0.0, g = 0.0;
        [loop] for (int x = 0; x < (int(row) < places.y ? places.x : 0); x++) {
            int2 block = int2((float2(x, row) + 0.5) / places * grid);
            float terms[6];
            bend_terms((float2(block) + 0.5) / grid, terms);
            float2 way = Found.Load(int3(block, 0)).xy, expected = 0.0;
            [unroll] for (i = 0; i < 6; i++) expected += bend[i] * terms[i];
            // At first roughly, then only what goes along closely.
            float slack = 1.0 + length(expected) * Share / float(1 << round);
            float2 off = (way - expected) / slack;
            float weight = 1.0 / (1.0 + dot(off, off));
            weight *= weight;
            float4 first = float4(terms[0], terms[1], terms[2], terms[3]) * weight;
            float2 second = float2(terms[4], terms[5]) * weight;
            a += first;
            b += float4(second, first.w * terms[1], first.w * terms[2]);
            c += float4(second.y * terms[1], second.y * terms[2], first.w * terms[3], first.w * terms[4]);
            d += float4(first.w * terms[5], second.y * terms[4], second.y * terms[5], 0.0);
            e += first * way.x;
            f += first * way.y;
            g += float4(second * way.x, second * way.y);
        }
        sums[row][0] = a;
        sums[row][1] = b;
        sums[row][2] = c;
        sums[row][3] = d;
        sums[row][4] = e;
        sums[row][5] = f;
        sums[row][6] = g;
        GroupMemoryBarrierWithGroupSync();
        if (row == 0) solve();
        GroupMemoryBarrierWithGroupSync();
    }
    if (row == 0) [loop] for (i = 0; i < 6; i++) Bend[uint2(i, 0)] = float4(bend[i], 0.0, 0.0);
}
