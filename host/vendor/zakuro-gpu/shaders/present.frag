#version 450
// compiled twice, as is and w/ STEREO defined, which draws the top screen's two pictures in one for 3D
//   glslc present.frag -o present.frag.spv
//   glslc -DSTEREO present.frag -o present_stereo.frag.spv
layout(location = 0) in vec2 uv;
layout(location = 0) out vec4 colour;
layout(set = 0, binding = 0) uniform sampler2D screen;
#ifdef STEREO
layout(set = 0, binding = 1) uniform sampler2D right_eye;
#endif
// where the screen lies in the image, its corner and size as texture coords,
// then the corners inset by half a texel, which samples stay inside so filtering takes nothing from around it
// the whole image when it holds just the screen
// then how a screen drawn bigger than its pixels gets filtered, 0 suave (bicubic), 1 nenhum (pixels), 2 nitido (CAS), 3 fxaa
layout(push_constant) uniform Crop {
    layout(offset = 16) vec4 area;
    vec4 bounds;
    int mode;
    float sharpness;
    // medarot: ordered (Bayer 8x8) dithering of the picture, levels per channel (0 = off) and the cell in window pixels
    int dither_levels;
    int dither_cell;
#ifdef STEREO
    // how the eyes are shown, 1 in red and cyan, 2 on alternate rows, if they swap, then where the right eye's picture lies
    int stereo;
    int swap;
    int unused;
    int unused2;
    vec4 right_area;
    vec4 right_bounds;
#endif
} crop;

vec3 sample_clamped(sampler2D image, vec2 p, vec4 bounds) {
    return texture(image, clamp(p, bounds.xy, bounds.zw)).rgb;
}

vec3 cas_filter(sampler2D image, vec2 at, vec4 bounds, vec2 size) {
    vec2 step = 1.0 / size;
    vec3 a = sample_clamped(image, at + vec2(0.0, -step.y), bounds);
    vec3 b = sample_clamped(image, at + vec2(-step.x, 0.0), bounds);
    vec3 e = sample_clamped(image, at, bounds);
    vec3 d = sample_clamped(image, at + vec2(step.x, 0.0), bounds);
    vec3 c = sample_clamped(image, at + vec2(0.0, step.y), bounds);

    vec3 min_c = min(min(a, b), min(d, c));
    min_c = min(min_c, e);
    vec3 max_c = max(max(a, b), max(d, c));
    max_c = max(max_c, e);

    vec3 amp = clamp(min(min_c, 2.0 - max_c) / max(max_c, vec3(1e-5)), 0.0, 1.0);
    vec3 w = -sqrt(amp) * 0.25;
    vec3 col = (a + b + d + c) * w + e;
    return clamp(col / (1.0 + 4.0 * w), 0.0, 1.0);
}

vec3 fxaa_filter(sampler2D image, vec2 at, vec4 bounds, vec2 size) {
    vec2 texel = 1.0 / size;
    vec3 rgbM  = sample_clamped(image, at, bounds);
    vec3 rgbNW = sample_clamped(image, at + vec2(-texel.x, -texel.y), bounds);
    vec3 rgbNE = sample_clamped(image, at + vec2( texel.x, -texel.y), bounds);
    vec3 rgbSW = sample_clamped(image, at + vec2(-texel.x,  texel.y), bounds);
    vec3 rgbSE = sample_clamped(image, at + vec2( texel.x,  texel.y), bounds);

    const vec3 luma = vec3(0.299, 0.587, 0.114);
    float lumaM  = dot(rgbM,  luma);
    float lumaNW = dot(rgbNW, luma);
    float lumaNE = dot(rgbNE, luma);
    float lumaSW = dot(rgbSW, luma);
    float lumaSE = dot(rgbSE, luma);

    float lumaMin = min(lumaM, min(min(lumaNW, lumaNE), min(lumaSW, lumaSE)));
    float lumaMax = max(lumaM, max(max(lumaNW, lumaNE), max(lumaSW, lumaSE)));
    float range = lumaMax - lumaMin;

    if (range < max(0.04, lumaMax * 0.125)) {
        return rgbM;
    }

    vec2 dir;
    dir.x = -((lumaNW + lumaNE) - (lumaSW + lumaSE));
    dir.y =  ((lumaNW + lumaSW) - (lumaNE + lumaSE));

    float dirReduce = max((lumaNW + lumaNE + lumaSW + lumaSE) * 0.25 * 0.03125, 0.0078125);
    float rcpDirMin = 1.0 / (min(abs(dir.x), abs(dir.y)) + dirReduce);
    dir = min(vec2(8.0), max(vec2(-8.0), dir * rcpDirMin)) * texel;

    vec3 rgbA = 0.5 * (
        sample_clamped(image, at + dir * (1.0 / 3.0 - 0.5), bounds) +
        sample_clamped(image, at + dir * (2.0 / 3.0 - 0.5), bounds));
    vec3 rgbB = rgbA * 0.5 + 0.25 * (
        sample_clamped(image, at + dir * -0.5, bounds) +
        sample_clamped(image, at + dir *  0.5, bounds));

    float lumaB = dot(rgbB, luma);
    if ((lumaB < lumaMin) || (lumaB > lumaMax)) {
        return rgbA;
    } else {
        return rgbB;
    }
}

vec3 bicubic_filter(sampler2D image, vec2 at, vec4 bounds, vec2 size) {
    vec2 texel = at * size - 0.5;
    vec2 f = fract(texel);
    texel = floor(texel);

    vec2 w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    vec2 w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    vec2 w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    vec2 w3 = f * f * (-0.5 + 0.5 * f);

    vec2 w12 = w1 + w2;
    vec2 tc12 = (texel + 1.0 + w2 / w12) / size;
    vec2 tc0 = (texel - 0.5) / size;
    vec2 tc3 = (texel + 2.5) / size;

    vec3 c0 = sample_clamped(image, vec2(tc12.x, tc0.y), bounds);
    vec3 c1 = sample_clamped(image, vec2(tc0.x, tc12.y), bounds);
    vec3 c2 = sample_clamped(image, vec2(tc12.x, tc12.y), bounds);
    vec3 c3 = sample_clamped(image, vec2(tc3.x, tc12.y), bounds);
    vec3 c4 = sample_clamped(image, vec2(tc12.x, tc3.y), bounds);

    return clamp(c2 * 0.6 + (c0 + c1 + c3 + c4) * 0.1, 0.0, 1.0);
}

// Integrate the exact overlap of each source texel with a destination pixel.
// The loop follows the whole footprint, including fractional resize factors.
vec3 area_filter(sampler2D image, vec2 at, vec4 bounds, vec2 size, vec2 footprint) {
    vec2 lo = at * size - footprint * 0.5;
    vec2 hi = lo + footprint;
    ivec2 first = ivec2(floor(lo));
    ivec2 last = ivec2(ceil(hi));
    ivec2 min_pixel = ivec2(ceil(bounds.xy * size - 0.5));
    ivec2 max_pixel = ivec2(floor(bounds.zw * size - 0.5));
    vec3 sum = vec3(0.0);
    float weight = 0.0;
    for (int y = first.y; y < last.y; ++y) {
        float wy = max(0.0, min(hi.y, float(y + 1)) - max(lo.y, float(y)));
        for (int x = first.x; x < last.x; ++x) {
            float wx = max(0.0, min(hi.x, float(x + 1)) - max(lo.x, float(x)));
            float w = wx * wy;
            sum += texelFetch(image, clamp(ivec2(x, y), min_pixel, max_pixel), 0).rgb * w;
            weight += w;
        }
    }
    return sum / max(weight, 1e-6);
}

vec3 supersampling(sampler2D image, vec2 at, vec4 bounds, vec2 size, vec2 covered) {
    if (max(covered.x, covered.y) <= 1.0) {
        return sample_clamped(image, at, bounds);
    }
    vec2 footprint = max(covered, vec2(1.0));
    vec3 center = area_filter(image, at, bounds, size, footprint);
    if (crop.sharpness <= 0.0) return center;
    vec2 step_uv = covered / size;
    vec3 neighbors = area_filter(image, at + vec2(step_uv.x, 0), bounds, size, footprint)
                   + area_filter(image, at - vec2(step_uv.x, 0), bounds, size, footprint)
                   + area_filter(image, at + vec2(0, step_uv.y), bounds, size, footprint)
                   + area_filter(image, at - vec2(0, step_uv.y), bounds, size, footprint);
    return clamp(center + crop.sharpness * 0.5 * (center - neighbors * 0.25), 0.0, 1.0);
}

// a screen drawn bigger than the window shows it gets averaged over every texel a window pixel covers,
// smoothing its edges like drawing at a higher res should
// one drawn smaller gets filtered as asked
// a bit over a texel a pixel still counts as one, at 1 to 1 the derivatives land on either side of it
vec3 shown(sampler2D image, vec4 area, vec4 bounds) {
    vec2 at = area.xy + uv * area.zw;
    vec2 size = vec2(textureSize(image, 0));
    vec2 covered = fwidth(at) * size;
    if (crop.mode == 4) return supersampling(image, at, bounds, size, covered);
    if (max(covered.x, covered.y) <= 1.001) {
        if (crop.mode == 1) {
            // nenhum: the nearest texel, its middle sampled
            vec2 texel = at * size;
            at = (floor(texel) + 0.5) / size;
            return sample_clamped(image, at, bounds);
        } else if (crop.mode == 2) {
            // nitido: CAS (Contrast Adaptive Sharpening)
            return cas_filter(image, at, bounds, size);
        } else if (crop.mode == 3) {
            // fxaa: Fast Approximate Anti-Aliasing
            return fxaa_filter(image, at, bounds, size);
        } else {
            // suave: bicubic filtering
            return bicubic_filter(image, at, bounds, size);
        }
    }
    // each sample is bilinear, so it already averages its four texels
    ivec2 taps = ivec2(clamp(ceil(covered), 1.0, 4.0));
    vec3 sum = vec3(0.0);
    for (int y = 0; y < taps.y; y++) {
        for (int x = 0; x < taps.x; x++) {
            vec2 offset = ((vec2(x, y) + 0.5) / vec2(taps) - 0.5) * covered / size;
            sum += texture(image, clamp(at + offset, bounds.xy, bounds.zw)).rgb;
        }
    }
    return sum / float(taps.x * taps.y);
}

// Bayer 8x8 threshold in 0..1 for a pixel
float bayer8(ivec2 p) {
    int x = p.x & 7, y = p.y & 7;
    int b0 = ((x & 1) ^ (y & 1)) * 2 + (y & 1);
    int b1 = (((x >> 1) & 1) ^ ((y >> 1) & 1)) * 2 + ((y >> 1) & 1);
    int b2 = (((x >> 2) & 1) ^ ((y >> 2) & 1)) * 2 + ((y >> 2) & 1);
    return (float(b0 * 16 + b1 * 4 + b2) + 0.5) / 64.0;
}

// quantize to `levels` per channel with the Bayer matrix pinned to the window's pixels, so it doesn't swim w/ the picture
vec3 dither(vec3 c) {
    if (crop.dither_levels <= 1) return c;
    float steps = float(crop.dither_levels - 1);
    ivec2 cell = ivec2(gl_FragCoord.xy) / max(crop.dither_cell, 1);
    float t = bayer8(cell) - 0.5;
    return clamp(floor(c * steps + 0.5 + t) / steps, 0.0, 1.0);
}

void main() {
#ifdef STEREO
    vec3 left = shown(screen, crop.area, crop.bounds);
    vec3 right = shown(right_eye, crop.right_area, crop.right_bounds);
    if (crop.swap != 0) {
        vec3 other = left;
        left = right;
        right = other;
    }
    if (crop.stereo == 1) {
        // Dubois' red and cyan projection, least squares over what the glasses let thru, less ghosting than the plain split
        vec3 red = vec3(dot(left, vec3(0.437, 0.449, 0.164)), dot(left, vec3(-0.062, -0.062, -0.024)), dot(left, vec3(-0.048, -0.050, -0.017)));
        vec3 cyan = vec3(dot(right, vec3(-0.011, -0.032, -0.007)), dot(right, vec3(0.377, 0.761, 0.009)), dot(right, vec3(-0.026, -0.093, 1.234)));
        colour = vec4(clamp(red + cyan, 0.0, 1.0), 1.0);
    } else {
        // window rows from the top, even ones the left eye's
        colour = vec4((int(gl_FragCoord.y) & 1) == 0 ? left : right, 1.0);
    }
#else
    colour = vec4(dither(shown(screen, crop.area, crop.bounds)), 1.0);
#endif
}
