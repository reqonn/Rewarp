// The camera's way at a place, from `camera.hlsl`.

void bend_terms(float2 share, out float terms[6]) {
    float2 a = share * 2.0 - 1.0;
    terms[0] = 1.0;
    terms[1] = a.x;
    terms[2] = a.y;
    terms[3] = a.x * a.x;
    terms[4] = a.x * a.y;
    terms[5] = a.y * a.y;
}

float2 bent(Texture2D<float4> bend, float2 share) {
    float terms[6];
    bend_terms(share, terms);
    float2 way = 0.0;
    [unroll] for (int i = 0; i < 6; i++) way += bend.Load(int3(i, 0, 0)).xy * terms[i];
    return way;
}
