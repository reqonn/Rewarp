// How the camera goes in every tile of 16 x 16, and the two ways in it that are the
// most different from that: a weapon swings the other way than the wall behind it.

Texture2D<float4> Ways : register(t0);
// How the camera turned until the picture after, and back to the one before.
Texture2D<float4> BendAfter : register(t1);
Texture2D<float4> BendBefore : register(t2);
RWTexture2D<float4> First : register(u0);
RWTexture2D<float4> Second : register(u1);
// That of the camera; 0 where nobody knows it.
RWTexture2D<float4> Camera : register(u2);

// A quarter of the tile is enough. What stands still passes nothing, and what goes
// on somewhere else than it came from is the edge between two things.
bool counts(int2 tile, int i, out float4 way) {
    way = at(Ways, tile * 16 + int2(i & 7, i >> 3) * 2, Source);
    float2 on = way.xy, came = -way.zw * Pace;
    return dot(way, way) > 0.25 && length(on - came) < 1.5 * Scale + 0.6 * max(length(on), length(came));
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 tile = int2(id.xy);
    if (any(tile >= Target)) return;
    float2 share = (float2(tile) + 0.5) * 16.0 / Source;
    float2 after = bent(BendAfter, share), before = bent(BendBefore, share);
    if (!After) after = -before * Pace;
    if (!Before) before = -after / Pace;
    float4 camera = After || Before ? float4(after, before) * Scale : 0.0;

    float4 first = camera, second = camera;
    float most = 0.0;
    int i;
    float4 w;
    [loop] for (i = 0; i < 64; i++) {
        if (!counts(tile, i, w)) continue;
        float off = dot(w - camera, w - camera);
        if (off > most) {
            most = off;
            first = w;
        }
    }
    most = 0.0;
    [loop] for (i = 0; i < 64; i++) {
        if (!counts(tile, i, w)) continue;
        float off = min(dot(w - camera, w - camera), dot(w - first, w - first));
        if (off > most) {
            most = off;
            second = w;
        }
    }
    First[id.xy] = first;
    Second[id.xy] = second;
    Camera[id.xy] = camera;
}
