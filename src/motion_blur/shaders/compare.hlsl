// How well a patch of one picture fits somewhere into the other.

Texture2D<float4> Now : register(t0);
Texture2D<float4> Then : register(t1);

// Every second pixel of 8 x 8, like the black fields of a chess board.
static const int SAMPLES = 32;
typedef float3 Patch[SAMPLES];

int2 field(int i) {
    int y = i >> 2;
    return int2(((i & 3) << 1) + (y & 1), y);
}

void take(int2 corner, int2 size, out Patch patch) {
    [loop] for (int i = 0; i < SAMPLES; i++) patch[i] = at(Now, corner + field(i), size).xyz;
}

// 0 is a perfect fit. Flashes change the brightness of everything, so that
// counts little.
float differs(Patch patch, int2 corner, int2 size) {
    float sum = 0.0, drift = 0.0, seen = 0.0;
    [loop] for (int i = 0; i < SAMPLES; i++) {
        int2 p = corner + field(i);
        float there = all(p >= 0) && all(p < size) ? 1.0 : 0.0;
        float3 d = (patch[i] - at(Then, p, size).xyz) * there;
        sum += min(abs(d.x), 0.3) + 0.5 * (abs(d.y) + abs(d.z));
        drift += d.x;
        seen += there;
    }
    // Mostly outside the picture: nothing can be said.
    if (seen < SAMPLES * 0.3) return 0.5;
    return (sum - 0.7 * abs(drift)) / seen + (1.0 - seen / SAMPLES) * 0.05;
}
