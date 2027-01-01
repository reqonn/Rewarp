// Where all that passes by goes the same way, nothing stands still and nothing is
// hidden: there only the light has to be collected.

Texture2D<float4> Middle : register(t0);
Texture2D<float4> Kind : register(t1);
// Whether a pixel stands still or something else passes it, from `settle.hlsl`.
Texture2D<float4> Special : register(t2);
RWTexture2D<unorm float4> Even : register(u0);

// As far as this is worth looking, in groups.
static const int MOST = 8;

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 p = int2(id.xy);
    if (any(p >= Target)) return;
    float4 own = Middle.Load(int3(p, 0));
    float off = Kind.Load(int3(p, 0)).x;
    // Where the light comes from, and a little more.
    float2 a = From < 0.0 ? own.zw * From : -own.xy * From, b = To < 0.0 ? own.zw * To : -own.xy * To;
    float2 more = off + 1.5;
    int2 from = int2(floor((p * GROUP + min(min(a, b), 0.0) - more) / GROUP));
    int2 to = int2(floor((p * GROUP + GROUP - 1.0 + max(max(a, b), 0.0) + more) / GROUP));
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
    Even[id.xy] = even ? 1.0 : 0.0;
}
