cbuffer Globals : register(b0) {
    float2 viewport;
    float text_contrast;
    float pad;
};

struct VSIn {
    float4 rect   : RECT;
    float4 uv     : UV;
    float4 clip   : CLIP;
    float4 color  : COLOR;
    float2 params : PARAMS;
    uint   kind   : KIND;
    uint   vid    : SV_VertexID;
};

struct PSIn {
    float4 pos : SV_Position;
    float2 local : LOCAL;
    float2 uv : UV;
    nointerpolation float4 color : COLOR;
    nointerpolation float2 size : SIZE;
    nointerpolation float4 clip : CLIP;
    nointerpolation float2 params : PARAMS;
    nointerpolation uint kind : KIND;
    nointerpolation float4 uv_rect : UV_RECT;
};

PSIn vs_main(VSIn i) {
    float2 corner = float2(i.vid & 1, i.vid >> 1);
    float2 p = i.rect.xy + corner * i.rect.zw;
    PSIn o;
    o.pos = float4(p / viewport * float2(2, -2) + float2(-1, 1), 0, 1);
    o.local = corner * i.rect.zw;
    o.uv = lerp(i.uv.xy, i.uv.zw, corner);
    o.color = float4(i.color.rgb * i.color.a, i.color.a);
    o.size = i.rect.zw;
    o.clip = i.clip;
    o.params = i.params;
    o.kind = i.kind;
    o.uv_rect = i.uv;
    return o;
}

Texture2D atlas : register(t0);
SamplerState samp : register(s0);

float rounded_box(float2 p, float2 half_size, float r) {
    float2 q = abs(p) - half_size + r;
    return length(max(q, 0)) + min(max(q.x, q.y), 0) - r;
}

float3 linear_rgb(float3 c) {
    return lerp(c / 12.92, pow((c + 0.055) / 1.055, 2.4), step(0.04045, c));
}

float3 encoded_rgb(float3 c) {
    return lerp(12.92 * c, 1.055 * pow(c, 1.0 / 2.4) - 0.055, step(0.0031308, c));
}

float4 terminal_glyph(PSIn i, float a) {
    if (a <= 0.0 || a >= 1.0 || i.color.a <= 0.0) return i.color * a;
    uint flags = (uint)i.params.y;
    if ((flags & 4u) != 0u) a += 0.18 * a * (1.0 - a);
    uint mode = flags & 3u;
    if (mode == 0u) return i.color * (a * (text_contrast + 1.0) / (a * text_contrast + 1.0));
    uint packed = (uint)i.params.x;
    float3 bg = float3(packed & 255u, (packed >> 8u) & 255u, packed >> 16u) / 255.0;
    float3 background = linear_rgb(bg);
    float3 foreground = linear_rgb(saturate(i.color.rgb / i.color.a));
    if (mode == 2u) a += 0.7 * dot(background - foreground, float3(0.2126, 0.7152, 0.0722)) * a * (1.0 - a);
    float3 mixed = encoded_rgb(lerp(background, foreground, a));
    float3 weights = max((mixed - bg) / max(1.0 - bg, 0.00001), (bg - mixed) / max(bg, 0.00001));
    float alpha = saturate(max(a, max(weights.r, max(weights.g, weights.b))));
    return float4(saturate(mixed - bg * (1.0 - alpha)), alpha) * i.color.a;
}

float4 ps_main(PSIn i) : SV_Target {
    float2 px = i.pos.xy;
    if (px.x < i.clip.x || px.y < i.clip.y || px.x >= i.clip.z || px.y >= i.clip.w) discard;
    if (i.kind == 6) return terminal_glyph(i, atlas.Sample(samp, i.uv).a);
    if (i.kind == 1) {
        float a = atlas.Sample(samp, i.uv).a;
        float k = text_contrast;
        a = a * (k + 1) / (a * k + 1);
        return i.color * a;
    }
    if (i.kind == 2) {
        return atlas.Sample(samp, i.uv) * i.color.a;
    }
    if (i.kind == 5) {
        uint width, height;
        atlas.GetDimensions(width, height);
        float2 inset = 0.5 / float2(width, height);
        float2 uv = lerp(i.uv_rect.xy, i.uv_rect.zw, frac(i.local / i.params));
        return atlas.SampleLevel(samp, clamp(uv, i.uv_rect.xy + inset, i.uv_rect.zw - inset), 0) * i.color.a;
    }
    float r = i.params.x;
    float border = i.params.y;
    float2 half_size = i.size * 0.5;
    if (i.kind == 3) {
        float2 shape = max(half_size - border, 0);
        float d = rounded_box(i.local - half_size, shape, min(r, min(shape.x, shape.y)));
        float a = 1 - smoothstep(-border, border, d);
        return i.color * (a * a);
    }
    if (i.kind == 4) {
        float thickness = max(r, 1);
        float amp = max(half_size.y - thickness, 0.5);
        float period = max(i.size.y * 2, 4);
        float wave = half_size.y + amp * sin(i.local.x / period * 6.2831853);
        float a = saturate(thickness * 0.5 + 0.5 - abs(i.local.y - wave));
        return i.color * a;
    }
    if (r <= 0 && border <= 0) return i.color;
    float d = rounded_box(i.local - half_size, half_size, min(r, min(half_size.x, half_size.y)));
    float a = saturate(0.5 - d);
    if (border > 0) a *= saturate(0.5 + d + border);
    return i.color * a;
}
