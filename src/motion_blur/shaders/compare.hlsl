// How well a patch of one picture fits somewhere into the other.

Texture2D<float4> Now : register(t0);
Texture2D<float4> Then : register(t1);

// 16 pixels spread over 8 x 8.
typedef float3 Patch[16];

int2 spread_out(int i) {
    int y = i >> 2;
    return int2(((i & 3) << 1) + (y & 1), y << 1);
}

Patch patch_at(int2 corner, int2 size) {
    Patch patch;
    [unroll] for (int i = 0; i < 16; i++) patch[i] = at(Now, corner + spread_out(i), size).xyz;
    return patch;
}

// 0 is a perfect fit. Flashes change the brightness of everything, so that
// counts little.
float differs(Patch patch, int2 corner, int2 size) {
    float sum = 0.0, drift = 0.0, seen = 0.0;
    [unroll] for (int i = 0; i < 16; i++) {
        int2 p = corner + spread_out(i);
        // Below 0 is a very large number here.
        float there = all(uint2(p) < uint2(size)) ? 1.0 : 0.0;
        float3 d = (patch[i] - Then.Load(int3(p, 0)).xyz) * there;
        d.x = clamp(d.x, -0.3, 0.3);
        sum += abs(d.x) + 0.5 * (abs(d.y) + abs(d.z));
        drift += d.x;
        seen += there;
    }
    // Mostly outside the picture: nothing can be said.
    if (seen < 16 * 0.3) return 0.5;
    return (sum - 0.7 * abs(drift)) / seen + (1.0 - seen / 16) * 0.05;
}
