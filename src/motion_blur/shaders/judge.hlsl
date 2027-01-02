// Whether two pictures belong together, from many places in them: how many of
// those that do not stand still are found in the other one. Some of them only
// look like another place by chance, but then what is further on went somewhere
// else.

Texture2D<float4> Moves : register(t0);
Texture2D<float4> Back : register(t1);
// How the camera turned.
Texture2D<float4> Bend : register(t2);
// Whether they belong together, how far the whole picture went, in pixels of the
// largest level, and the share of places that say so.
RWTexture2D<float4> Verdict : register(u0);

static const int2 PLACES = int2(32, 18);
// So far apart that chance did not lead both of them the same way.
static const int2 FURTHER[4] = { int2(5, 0), int2(-5, 0), int2(0, 3), int2(0, -3) };
// Shares are counted in thousandths.
static const float WHOLE = 1000.0;

// The way of each place, and how sure it is.
groupshared float3 seen[32 * 18];
groupshared uint rests, goes, far, agree;

// How much another place speaks for the way of this one.
float speaks(int2 p, float2 way) {
    if (any(p < 0) || any(p >= PLACES)) return 0.0;
    float3 other = seen[p.y * PLACES.x + p.x];
    if (all(other.xy == 0.0)) return other.z;
    float slack = 3.0 + 0.3 * max(length(way), length(other.xy));
    return other.z * (1.0 - smoothstep(slack, 1.5 * slack, length(way - other.xy)));
}

[numthreads(32, 18, 1)]
void main(uint3 id : SV_GroupThreadID, uint index : SV_GroupIndex) {
    int2 size = Source, p = int2((float2(id.xy) + 0.5) / PLACES * size);
    float4 there = Moves.Load(int3(p, 0));
    float3 own = float3(there.xy, trust(there, at(Back, int2(round(float2(p) + there.xy)), size)));
    seen[index] = own;
    if (index == 0) {
        rests = 0;
        goes = 0;
        far = 0;
        agree = 0;
    }
    GroupMemoryBarrierWithGroupSync();
    if (all(own.xy == 0.0)) {
        InterlockedAdd(rests, uint(own.z * WHOLE));
    } else {
        float most = 0.0;
        [unroll] for (int i = 0; i < 4; i++) most = max(most, speaks(int2(id.xy) + FURTHER[i], own.xy));
        InterlockedAdd(goes, uint(own.z * most * WHOLE));
    }
    float2 camera = bent(Bend, (float2(p) + 0.5) / size);
    InterlockedAdd(far, uint(min(length(camera), 2000.0) * 100.0));
    float off = 1.5 + 0.15 * length(camera);
    InterlockedAdd(agree, uint(own.z * (1.0 - smoothstep(off, 2.0 * off, length(own.xy - camera))) * WHOLE));
    GroupMemoryBarrierWithGroupSync();
    if (index == 0) {
        float all_places = PLACES.x * PLACES.y * WHOLE, still = rests / all_places;
        float found = goes / max(all_places - rests, all_places * 0.02);
        // A map and a score stay after a cut as well, but not half of it.
        float together = max(smoothstep(0.06, 0.11, found), smoothstep(0.25, 0.4, still));
        Verdict[uint2(0, 0)] = float4(together, far / (PLACES.x * PLACES.y * 100.0), agree / all_places, still);
    }
}
