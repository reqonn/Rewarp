// Where all that passes by goes the same way, nothing stands still and nothing is
// hidden: there only the light has to be collected. Elsewhere it is good to know
// what can get there at all.

Texture2D<float4> Middle : register(t0);
Texture2D<float4> Kind : register(t1);
// Whether a pixel stands still or something else passes it, from `settle.hlsl`.
Texture2D<float4> Special : register(t2);
Texture2D<float4> AroundFirst : register(t3);
Texture2D<float4> AroundSecond : register(t4);
Texture2D<float4> Camera : register(t5);
// Whether that is so while the shutter is open, and during a single step of that
// time. And which of the ways around get there in both, as sums of `Other::from`.
RWTexture2D<unorm float4> Even : register(u0);

// As far as this is worth looking, in groups.
static const int MOST = 16;
static const int MOST_STEPS = 32;

// Where the light of a way comes from at the beginning and at the end of a time.
float4 ends(float4 way, float2 time) {
    return -float4(gone(way, time.x), gone(way, time.y));
}

// Whether all of a group `q` is the same thing as the whole of this one.
bool same(int2 q, float4 own, float off) {
    float slack = 0.75 + SAME * Wide * max(min(length(own.xy), length(own.zw)) - off, 0.0);
    return (length(Middle.Load(int3(q, 0)) - own) + Kind.Load(int3(q, 0)).x + off) * Wide <= slack;
}

// Whether all there is on the way of this group goes along with it.
bool alone(int2 p, float4 own, float off, float2 time) {
    float4 e = ends(own, time);
    // And a little more.
    float more = off + 1.5;
    int2 from = int2(floor((p * GROUP + min(min(e.xy, e.zw), 0.0) - more) / GROUP));
    int2 to = int2(floor((p * GROUP + GROUP - 1.0 + max(max(e.xy, e.zw), 0.0) + more) / GROUP));
    from = max(from, int2(0, 0));
    to = min(to, Target - 1);
    bool even = all(to - from < MOST);
    [loop] for (int y = from.y; y <= to.y && even; y++)
        [loop] for (int x = from.x; x <= to.x && even; x++)
            even = same(int2(x, y), own, off) && Special.Load(int3(x, y, 0)).x == 0.0;
    return even;
}

// Whether something else that goes this way gets to this group.
bool reached(int2 p, float4 own, float off, float4 way, float2 time) {
    float4 e = ends(way, time);
    float slack = 0.75 + SAME * Wide * max(length(way.xy), length(way.zw));
    int count = clamp(int(ceil((length(e.xy) + length(e.zw)) / GROUP)), 1, MOST_STEPS);
    bool gets = false;
    [loop] for (int i = 0; i <= count && !gets; i++) {
        float2 from = p * GROUP - gone(way, lerp(time.x, time.y, float(i) / count));
        [unroll] for (int k = 0; k < 4; k++) {
            int3 q = int3(floor((from + int2(k & 1, k >> 1) * (GROUP - 1)) / GROUP), 0);
            bool there = all(q.xy >= 0) && all(q.xy < Target) && (length(Middle.Load(q) - way) - Kind.Load(q).x) * Wide <= slack;
            gets = gets || there && !same(q.xy, own, off);
        }
    }
    return gets;
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 p = int2(id.xy);
    if (any(p >= Target)) return;
    float4 own = Middle.Load(int3(p, 0));
    float off = Kind.Load(int3(p, 0)).x;
    int2 middle = p * GROUP + GROUP / 2, tile = middle / (Scale * 16), tiles = size_of(Camera);
    Others others = passes_by(AroundFirst, AroundSecond, Camera, middle, own, 0.0);

    float2 open = float2(From, To);
    float4 ways[3] = { at(AroundFirst, tile, tiles), at(AroundSecond, tile, tiles), others.camera };
    int2 get_here = 0;
    int i;
    [loop] for (i = 0; i < 3; i++) if (reached(p, own, off, ways[i], open)) get_here.x += 1 << i;

    // Where a group is all there is nobody sees what passes behind it.
    int in_front = 0;
    float far = max(length_of(own) - off * (abs(From) + abs(To)), 0.0);
    for (i = 0; i < 2; i++) {
        Other other = others.all[i];
        if (!other.there) continue;
        if (other.front > 0.0) in_front += other.from;
        if (get_here.x & other.from) far = max(far, length_of(other.way));
    }
    bool2 even = !(get_here.x & in_front) && alone(p, own, off, open);
    [branch] if (!even.x) {
        // The time of one step; see `expose.hlsl`.
        float2 step = float2(-0.5, 0.5) * (To - From) / close_steps(far);
        [loop] for (i = 0; i < 3; i++) if ((get_here.x & 1 << i) && reached(p, own, off, ways[i], step)) get_here.y += 1 << i;
        even.y = !(get_here.y & in_front) && alone(p, own, off, step);
    }
    Even[id.xy] = float4(even, get_here / 255.0);
}
