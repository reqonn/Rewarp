// From whole pixels to parts of one.

Texture2D<float4> Found : register(t2);
RWTexture2D<float4> Exact : register(u0);

// Where a curve through three costs is lowest.
float lowest(float left, float middle, float right) {
    float bend = left - 2.0 * middle + right;
    return bend > 1e-5 ? clamp(0.5 * (left - right) / bend, -0.5, 0.5) : 0.0;
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(int2(id.xy) >= Target)) return;
    int2 size = Source, corner = int2(id.xy) * BLOCK - 2;
    float4 found = Found.Load(int3(id.xy, 0));
    Patch patch = patch_at(corner, size);
    // Here, then left, right, above and below.
    float middle = 0.0;
    float4 next = 0.0;
    [loop] for (int i = 0; i < 5; i++) {
        float4 is = float4(i == 1, i == 2, i == 3, i == 4);
        float cost = differs(patch, corner + int2(found.xy) + int2(is.y - is.x, is.w - is.z), size);
        if (i == 0) middle = cost;
        next += cost * is;
    }
    float2 part = float2(lowest(next.x, middle, next.y), lowest(next.z, middle, next.w));
    // What stands still stays exactly where it is, and a page scrolls by whole pixels.
    bool exact = middle < (all(found.xy == 0.0) ? 0.006 : 0.002);
    Exact[id.xy] = float4(found.xy + (exact ? 0.0 : part), middle, 0.0);
}
