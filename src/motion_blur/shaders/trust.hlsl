// Whether a vector leads to the same thing: it looks alike, and from there it
// goes back to where it came from.
float trust(float4 there, float4 back) {
    float far = length(there.xy);
    float fits = 1.0 - smoothstep(0.04, 0.1, there.z);
    return fits * (1.0 - smoothstep(1.0 + 0.05 * far, 3.0 + 0.15 * far, length(there.xy + back.xy)));
}
