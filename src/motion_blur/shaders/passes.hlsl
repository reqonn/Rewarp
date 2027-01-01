// What else may be where a pixel is while the shutter is open. What goes along
// with the camera is the scenery, and everything that goes another way is in front
// of it: the weapon, other players, the score.

// How much a way is that of the camera.
float with_camera(float4 way, float4 camera) {
    float far = max(length(camera.xy), length(camera.zw));
    float off = max(length(way.xy - camera.xy) * After, length(way.zw - camera.zw) * Before);
    float slack = 2.0 * Scale + 0.12 * far;
    return 1.0 - smoothstep(slack, 2.0 * slack, off);
}

struct Other {
    float4 way;
    // Whether it is in front of what is here.
    float front;
    // It goes so differently that it matters.
    bool there;
};

struct Others {
    // The second one is in front of the first.
    Other all[2];
    // Whether what is here is in front of the scenery.
    float own_front;
    float4 camera;
};

// What passes a pixel that goes the way `own`. The three sheets are those of
// `around.hlsl`. `hidden`: how sure it is that something covers the pixel.
Others passes_by(Texture2D<float4> ways_first, Texture2D<float4> ways_second, Texture2D<float4> cameras, int2 p, float4 own, float hidden) {
    int2 tiles = size_of(cameras), tile = p / (Scale * 16);
    float4 first = at(ways_first, tile, tiles), second = at(ways_second, tile, tiles);
    float4 camera = cameras.SampleLevel(Between, (float2(p) + 0.5) / (Scale * 16) / tiles, 0);
    Others o;
    o.camera = camera;
    float like = with_camera(own, camera) * Sure;
    o.own_front = Sure - like;
    o.all[0].way = first;
    o.all[1].way = second;
    bool front = o.own_front > 0.5;
    if (front) {
        // Of the two the one that is something else.
        o.all[1].way = dot(first - own, first - own) >= dot(second - own, second - own) ? first : second;
        o.all[0].way = camera;
    }
    [unroll] for (int i = 0; i < 2; i++) {
        float4 way = o.all[i].way;
        o.all[i].front = front ? 0.0 : max(like * (1.0 - with_camera(way, camera)), hidden * (1.0 - Sure));
        o.all[i].there = max(length(way.xy - own.xy), length(way.zw - own.zw)) * Wide > 2.0;
    }
    if (all(first == second)) o.all[1].there = o.all[1].there && front;
    return o;
}
