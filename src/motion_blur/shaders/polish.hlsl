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
    if (any(int2(id.xy) >= size_of(Exact))) return;
    int2 size = size_of(Now), corner = int2(id.xy) * BLOCK - 2;
    float4 found = Found.Load(int3(id.xy, 0));
    Patch patch;
    take(corner, size, patch);
    int2 by = corner + int2(found.xy);
    float middle = differs(patch, by, size);
    float2 part;
    part.x = lowest(differs(patch, by - int2(1, 0), size), middle, differs(patch, by + int2(1, 0), size));
    part.y = lowest(differs(patch, by - int2(0, 1), size), middle, differs(patch, by + int2(0, 1), size));
    // What stands still stays exactly where it is.
    bool still = all(found.xy == 0.0) && middle < 0.006;
    Exact[id.xy] = float4(found.xy + (still ? 0.0 : part), middle, 0.0);
}
