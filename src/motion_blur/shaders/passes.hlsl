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
    // Which of the three sheets it is from: 1 the first, 2 the second, 4 that of
    // the camera.
    int from;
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
    o.all[0].from = 1;
    o.all[1].way = second;
    o.all[1].from = 2;
    bool front = o.own_front > 0.5;
    if (front) {
        // Of the two the one that is something else.
        if (dot(first - own, first - own) >= dot(second - own, second - own)) o.all[1] = o.all[0];
        o.all[0].way = camera;
        o.all[0].from = 4;
    }
    [unroll] for (int i = 0; i < 2; i++) {
        float4 way = o.all[i].way;
        o.all[i].front = front ? 0.0 : max(like * (1.0 - with_camera(way, camera)), hidden * (1.0 - Sure));
        o.all[i].there = max(length(way.xy - own.xy), length(way.zw - own.zw)) * Wide > 2.0;
    }
    if (all(first == second)) o.all[1].there = o.all[1].there && front;
    return o;
}

// Where something is at a time.
float2 gone(float4 way, float t) {
    return t >= 0.0 ? way.xy * t : way.zw * -t;
}

float length_of(float4 way) {
    return length(gone(way, From)) + length(gone(way, To));
}

// How far apart two ways of the same thing may be, as a part of the way.
static const float SAME = 0.35;

// Steps along the way where not everything goes the same way. As many pixels are
// from one to the next as long as there are not too many: the edges of things
// would show every single step.
static const float CLOSER = 2.5;
static const int MORE = 16;

int close_steps(float far) {
    return clamp(int(ceil(far / CLOSER)), 1, MORE);
}
