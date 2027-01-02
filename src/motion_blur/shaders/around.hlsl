// The two ways that are the most different from that of the camera, of all that
// get to a tile while the shutter is open.

Texture2D<float4> First : register(t0);
Texture2D<float4> Second : register(t1);
Texture2D<float4> Camera : register(t2);
RWTexture2D<float4> AroundFirst : register(u0);
RWTexture2D<float4> AroundSecond : register(u1);

// So many tiles to each side are looked at.
static const int FAR = 4;
// Pixels of the largest level in a tile.
static const float TILE = 16.0;

// Whether a way from a tile that is so far off gets here.
bool gets_here(float2 off, float2 way) {
    way *= Wide / (TILE * Scale);
    // The place on it that is the closest.
    float t = saturate(dot(-off, way) / max(dot(way, way), 1e-6));
    return all(abs(off + way * t) < 1.5);
}

bool counts(int2 o, float4 way) {
    return gets_here(float2(o), way.xy) || gets_here(float2(o), way.zw);
}

// The most different one from two others.
float4 most_different(int2 p, int2 size, float4 from, float4 other) {
    float4 best = from;
    float most = 0.0;
    [loop] for (int y = -FAR; y <= FAR; y++)
        [loop] for (int x = -FAR; x <= FAR; x++) {
            int2 q = p + int2(x, y);
            if (any(q < 0) || any(q >= size)) continue;
            float4 two[2] = { First.Load(int3(q, 0)), Second.Load(int3(q, 0)) };
            [unroll] for (int i = 0; i < 2; i++) {
                float4 w = two[i];
                float off = min(dot(w - from, w - from), dot(w - other, w - other));
                if (off > most && counts(int2(x, y), w)) {
                    most = off;
                    best = w;
                }
            }
        }
    return best;
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 size = Target, p = int2(id.xy);
    if (any(p >= size)) return;
    float4 camera = Camera.Load(int3(p, 0));
    float4 first = most_different(p, size, camera, camera);
    AroundFirst[id.xy] = first;
    AroundSecond[id.xy] = most_different(p, size, camera, first);
}
