// What the pixels of each 8 x 8 have in common. Mostly all of them go the same
// way, and then they need no closer look.

Texture2D<float4> Ways : register(t0);
Texture2D<float4> Hidden : register(t1);
// The way in the middle between all that there are.
RWTexture2D<float4> Middle : register(u0);
// How far the others are from it at most, the shortest of them, whether
// something is hidden, and whether something stands still.
RWTexture2D<float4> Kind : register(u1);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(int2(id.xy) >= Target)) return;
    // Every place that one of the pixels may take its way from.
    float2 corner = float2(id.xy * GROUP) + 0.5;
    int2 from = int2(floor(corner / Scale - 0.5)), to = int2(floor((corner + GROUP - 1.0) / Scale - 0.5)) + 1;
    float4 low = 1e9, high = -1e9;
    float shortest = 1e9, hidden = 0.0, rests = 0.0;
    [loop] for (int y = from.y; y <= to.y; y++)
        [loop] for (int x = from.x; x <= to.x; x++) {
            float4 way = at(Ways, int2(x, y), Source), known = at(Hidden, int2(x, y), Source);
            low = min(low, way);
            high = max(high, way);
            shortest = min(shortest, length(way));
            hidden = max(hidden, max(known.x, known.y));
            rests = max(rests, known.w);
        }
    Middle[id.xy] = (low + high) * 0.5;
    Kind[id.xy] = float4(length(high - low) * 0.5, shortest, hidden, rests);
}
