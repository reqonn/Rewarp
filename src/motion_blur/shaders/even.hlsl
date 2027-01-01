// Where all that passes by goes the same way, nothing stands still and nothing is
// hidden: there only the light has to be collected.

Texture2D<float4> Middle : register(t0);
Texture2D<float4> Kind : register(t1);
// Whether a pixel stands still or something else passes it, from `settle.hlsl`.
Texture2D<float4> Special : register(t2);
Texture2D<float4> AroundFirst : register(t3);
Texture2D<float4> AroundSecond : register(t4);
Texture2D<float4> Camera : register(t5);
RWTexture2D<unorm float4> Even : register(u0);

// As far as this is worth looking, in groups.
static const int MOST = 8;
static const int MOST_STEPS = 32;

// Where the light of a way comes from at the beginning and at the end.
float4 ends(float4 way) {
    return float4(From < 0.0 ? way.zw * From : -way.xy * From, To < 0.0 ? way.zw * To : -way.xy * To);
}

// Whether all there is on the way of this group goes along with it.
bool alone(int2 p, float4 own, float off) {
    float4 e = ends(own);
    // And a little more.
    float more = off + 1.5;
    int2 from = int2(floor((p * GROUP + min(min(e.xy, e.zw), 0.0) - more) / GROUP));
    int2 to = int2(floor((p * GROUP + GROUP - 1.0 + max(max(e.xy, e.zw), 0.0) + more) / GROUP));
    from = max(from, int2(0, 0));
    to = min(to, Target - 1);
    bool even = all(to - from < MOST);
    float slack = 0.75 + 0.15 * Wide * max(min(length(own.xy), length(own.zw)) - off, 0.0);
    [loop] for (int y = from.y; y <= to.y && even; y++)
        [loop] for (int x = from.x; x <= to.x && even; x++) {
            float4 kind = Kind.Load(int3(x, y, 0));
            float apart = length(Middle.Load(int3(x, y, 0)) - own) + kind.x + off;
            even = apart * Wide <= slack && Special.Load(int3(x, y, 0)).x == 0.0;
        }
    return even;
}

// Whether something that goes another way gets to this group.
bool reached(int2 p, float4 way) {
    float4 e = ends(way);
    float slack = 0.75 + 0.35 * Wide * max(length(way.xy), length(way.zw));
    int count = clamp(int(ceil((length(e.xy) + length(e.zw)) / GROUP)), 1, MOST_STEPS);
    bool gets = false;
    [loop] for (int i = 0; i <= count && !gets; i++) {
        float t = lerp(From, To, float(i) / count);
        float2 from = p * GROUP + (t < 0.0 ? way.zw * t : -way.xy * t);
        [unroll] for (int k = 0; k < 4; k++) {
            int3 q = int3(floor((from + int2(k & 1, k >> 1) * (GROUP - 1)) / GROUP), 0);
            gets = gets || all(q.xy >= 0) && all(q.xy < Target) && (length(Middle.Load(q) - way) - Kind.Load(q).x) * Wide <= slack;
        }
    }
    return gets;
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 p = int2(id.xy);
    if (any(p >= Target)) return;
    float4 own = Middle.Load(int3(p, 0));
    bool even = alone(p, own, Kind.Load(int3(p, 0)).x);
    [branch] if (even) {
        Others others = passes_by(AroundFirst, AroundSecond, Camera, p * GROUP + GROUP / 2, own, 0.0);
        if (others.all[0].there) even = !reached(p, others.all[0].way);
        if (even && others.all[1].there) even = !reached(p, others.all[1].way);
    }
    Even[id.xy] = even ? 1.0 : 0.0;
}
