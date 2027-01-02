// In front of every program of the motion blur.

// What the processor tells. Not every program reads all of it.
cbuffer Told : register(b0) {
    // How far the first search goes, each way.
    int2 Reach;
    // Pixels of the picture for each one of the largest level.
    int Scale;
    // How many levels there are below this one.
    int Below;
    // The piece of time that counts, in steps from picture to picture.
    float From;
    float To;
    // How much this picture counts in the exposure.
    float Share;
    // Most steps along the way.
    int Most;
    // The pair before and the pair after this picture are there.
    int Before;
    int After;
    // Length of the step after, in steps before.
    float Pace;
    // The furthest the exposure goes from its picture, in steps.
    float Wide;
    // When the picture is in the whole exposure, which goes from -1 to 1, and how
    // much of that goes by in a step before it and in one after it.
    float At;
    float RateBefore;
    float RateAfter;
    // How sure it is that the way of the camera is known.
    float Sure;
    // Size of the first thing that is read, and of the first that is written.
    int2 Source;
    int2 Target;
};

SamplerState Between : register(s0);

// How bright the eye sees each colour.
static const float3 LIGHT = float3(0.2126, 0.7152, 0.0722);
// A vector for every block of 4 x 4, found by comparing the 8 x 8 around it.
static const int BLOCK = 4;
// As many pixels of the picture, each way, are looked at together where they are
// alike. The same as the threads in a group.
static const int GROUP = 8;
// Traces are not longer than this, in pixels.
static const float FURTHEST = 512.0;

int2 size_of(Texture2D<float4> t) {
    uint w, h;
    t.GetDimensions(w, h);
    return int2(w, h);
}

float4 at(Texture2D<float4> t, int2 p, int2 size) {
    return t.Load(int3(clamp(p, int2(0, 0), size - 1), 0));
}

// 1 as long as two things move about the same after this picture (`t` above 0)
// or before it. `share`: how far apart they may be, as a part of the way.
float together(float4 a, float4 b, float t, float share) {
    float2 x = (t >= 0.0 ? a.xy : a.zw) * Wide, y = (t >= 0.0 ? b.xy : b.zw) * Wide;
    float slack = 0.75 + share * length(y);
    // What stands still never leaves a trace in what moves.
    float rests = smoothstep(0.5, 1.0, length(y)) * (1.0 - smoothstep(0.0, 0.5, length(x)));
    return (1.0 - smoothstep(slack, 2.5 * slack, length(x - y))) * (1.0 - rests);
}
