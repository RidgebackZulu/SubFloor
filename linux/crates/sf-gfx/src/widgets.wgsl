// SubFloor's front panel: every knob, button, fader, meter and display window is drawn here,
// analytically (signed distances and a little lighting), so it is sharp at any scale.
//
// Each widget is one instanced quad; the fragment shader picks the look from `kind`.

struct Globals {
    screen: vec4<f32>,   // width px, height px, scale (px per point), time s
};

struct Widget {
    rect: vec4<f32>,     // x, y, w, h px
    kind: vec4<u32>,     // kind, flags, seed, _
    p: vec4<f32>,
    c0: vec4<f32>,
    c1: vec4<f32>,
    c2: vec4<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var<storage, read> widgets: array<Widget>;

const PANEL: u32 = 0u;
const WELL: u32 = 1u;
const KNOB: u32 = 2u;
const BUTTON: u32 = 3u;
const FADER: u32 = 4u;
const METER: u32 = 5u;
const DIGIT: u32 = 6u;
const LAMP: u32 = 7u;
const SCREW: u32 = 8u;
const GROOVE: u32 = 9u;

const PI: f32 = 3.14159265;
// The light comes from the upper left.
const LIGHT: vec2<f32> = vec2<f32>(-0.45, -0.89);

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) @interpolate(flat) index: u32,
};

fn margin(w: Widget) -> f32 {
    let s = g.screen.z;
    switch w.kind.x {
        case 0u: { return 0.0; }
        case 6u: { return w.rect.z * 0.6; }
        case 7u: { return w.rect.z * 1.2; }
        default: { return 10.0 * s + max(w.rect.z, w.rect.w) * 0.06; }
    }
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VsOut {
    let w = widgets[ii];
    let m = margin(w);
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let c = corners[vi];
    let local = vec2<f32>(-m, -m) + c * (w.rect.zw + 2.0 * m);
    let px = w.rect.xy + local;
    var out: VsOut;
    out.pos = vec4<f32>(px.x / g.screen.x * 2.0 - 1.0, 1.0 - px.y / g.screen.y * 2.0, 0.0, 1.0);
    out.local = local;
    out.index = ii;
    return out;
}

// MARK: Helpers

fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn noise1(x: f32, seed: f32) -> f32 {
    let i = floor(x);
    let f = fract(x);
    let a = hash12(vec2<f32>(i, seed));
    let b = hash12(vec2<f32>(i + 1.0, seed));
    return mix(a, b, f * f * (3.0 - 2.0 * f));
}

fn sd_box(p: vec2<f32>, half: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - half + vec2<f32>(r, r);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn seg_dist(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let t = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    return length(pa - ba * t);
}

fn rot(p: vec2<f32>, a: f32) -> vec2<f32> {
    let c = cos(a);
    let s = sin(a);
    return vec2<f32>(c * p.x - s * p.y, s * p.x + c * p.y);
}

/// Angle of `p` measured clockwise from straight up.
fn angle_up(p: vec2<f32>) -> f32 {
    return atan2(p.x, -p.y);
}

fn over(dst: vec4<f32>, rgb: vec3<f32>, a: f32) -> vec4<f32> {
    // Premultiplied "over".
    let aa = clamp(a, 0.0, 1.0);
    return vec4<f32>(rgb * aa, aa) + dst * (1.0 - aa);
}

fn soft_shadow(d: f32, blur: f32, strength: f32) -> f32 {
    return strength * (1.0 - smoothstep(-blur * 0.5, blur, d));
}

/// Spun (circularly brushed) metal: concentric micro-grooves and the bow-tie highlight that
/// follows the light.
fn spun_metal(q: vec2<f32>, radius: f32, tint: vec3<f32>, spin: f32) -> vec3<f32> {
    let r = length(q);
    let th = atan2(q.y, q.x);
    let la = atan2(LIGHT.y, LIGHT.x);
    let lobe = pow(abs(cos(th - la)), 6.0) * 0.30 + pow(abs(cos(th - la)), 60.0) * 0.35;
    let grooves = (hash12(vec2<f32>(floor(r * 0.9), 3.0)) - 0.5) * 0.05;
    let dome = -dot(q / max(radius, 1.0), LIGHT) * 0.10;
    return tint * (0.78 + dome + grooves) + vec3<f32>(lobe);
}

// MARK: Faceplate

fn panel(w: Widget, p: vec2<f32>) -> vec4<f32> {
    let half = w.rect.zw * 0.5;
    let d = sd_box(p - half, half, w.p.x);
    if (d > 0.5) {
        return vec4<f32>(0.0);
    }
    let s = g.screen.z;
    var col = w.c1.rgb;
    // Light falls off a little down the panel.
    col *= 1.04 - 0.08 * (p.y / max(w.rect.w, 1.0));
    // Brushed aluminium: long horizontal streaks plus fine grain.
    let seed = f32(w.kind.z % 97u);
    let streak = noise1(p.y * 0.45 / s + floor(p.x / (260.0 * s)) * 17.0, seed) - 0.5;
    let grain = hash12(vec2<f32>(floor(p.x / (3.0 * s)), floor(p.y / s))) - 0.5;
    col += vec3<f32>(streak * 0.030 + grain * 0.012) * w.c2.x;
    // A soft bevel all round: lit along the top and left, shaded along the bottom and right.
    let edge = -d;
    let dir = normalize((p - half) / half + vec2<f32>(1e-4));
    let bevel = 1.0 - smoothstep(0.0, 2.5 * s, edge);
    col += vec3<f32>(bevel * w.c2.y * -dot(dir, LIGHT) * 0.25);
    return vec4<f32>(col, 1.0) * clamp(0.5 - d, 0.0, 1.0);
}

// A recessed window: a display glass, a meter's well, an LCD.
fn well(w: Widget, p: vec2<f32>) -> vec4<f32> {
    let s = g.screen.z;
    let half = w.rect.zw * 0.5;
    let d = sd_box(p - half, half, w.p.x);
    var out = vec4<f32>(0.0);
    // The lip outside the recess catches the light along the bottom.
    let dir = normalize((p - half) / half + vec2<f32>(1e-4));
    if (d > 0.0) {
        let lip = (1.0 - smoothstep(0.0, 1.6 * s, d)) * max(0.0, dot(dir, -LIGHT));
        let dark = (1.0 - smoothstep(0.0, 1.6 * s, d)) * max(0.0, dot(dir, LIGHT));
        out = over(out, vec3<f32>(1.0), lip * 0.18 * w.c2.y);
        out = over(out, vec3<f32>(0.0), dark * 0.45);
        return out;
    }
    var col = w.c1.rgb;
    // The recess shadow falls along the inner top and left edges.
    let depth = max(w.c2.x * s, 1.0);
    let inner = 1.0 - smoothstep(0.0, depth, -d);
    let from_light = 0.35 + 0.65 * max(0.0, dot(dir, LIGHT));
    col *= 1.0 - 0.75 * inner * from_light;
    // Glass: a faint sheen across the top.
    let sheen = w.c2.z * 0.05 * (1.0 - smoothstep(0.0, w.rect.w * 0.55, p.y));
    col += vec3<f32>(sheen);
    return vec4<f32>(col, 1.0) * clamp(0.5 - d, 0.0, 1.0);
}

// An engraved line round a group of controls.
fn groove(w: Widget, p: vec2<f32>) -> vec4<f32> {
    let s = g.screen.z;
    let half = w.rect.zw * 0.5;
    let d = sd_box(p - half, half, w.p.x);
    let dark = 1.0 - smoothstep(0.0, 0.9 * s, abs(d));
    let light = 1.0 - smoothstep(0.0, 0.9 * s, abs(d - 1.1 * s));
    var out = vec4<f32>(0.0);
    out = over(out, vec3<f32>(1.0), light * 0.10);
    out = over(out, vec3<f32>(0.0), dark * 0.55);
    return out;
}

// MARK: Knobs

fn knob(w: Widget, p: vec2<f32>) -> vec4<f32> {
    let s = g.screen.z;
    let c = w.rect.zw * 0.5;
    let q = p - c;
    let rt = min(w.rect.z, w.rect.w) * 0.5;
    let style = u32(w.p.y + 0.5);
    let ang = w.p.x;
    let tint = w.c1.rgb;
    var out = vec4<f32>(0.0);
    let r = length(q);
    let th = angle_up(q);

    // The LED ring (small knobs and selectors): dots from the ring's start to its end, lit up to
    // the pointer.
    var rk = rt * 0.70;
    if (style == 1u) {
        rk = rt * 0.97;
    }
    if (w.c2.z > 0.5 && style != 1u) {
        let a0 = w.c2.x;
        let a1 = w.c2.y;
        var n = w.c2.w;
        if (n < 2.0) {
            n = 25.0;
        }
        let k = clamp(round((th - a0) / (a1 - a0) * (n - 1.0)), 0.0, n - 1.0);
        let a = a0 + (a1 - a0) * k / (n - 1.0);
        let dc = vec2<f32>(sin(a), -cos(a)) * rt * 0.90;
        let dd = length(q - dc);
        let dot_r = rt * 0.045 + 0.6 * s;
        let lo = min(w.p.w, ang);
        let hi = max(w.p.w, ang);
        let lit = select(0.0, 1.0, a >= lo - 1e-3 && a <= hi + 1e-3);
        let off_col = w.c0.rgb * 0.10 + vec3<f32>(0.05);
        let on_col = mix(w.c0.rgb, vec3<f32>(1.0), 0.25);
        let cov = clamp(dot_r - dd + 0.5, 0.0, 1.0);
        let glow = exp(-max(dd - dot_r, 0.0) / (dot_r * 1.2)) * lit * 0.55;
        out = over(out, w.c0.rgb, glow);
        out = over(out, mix(off_col, on_col, lit), cov);
    }

    // The drop shadow.
    let sh = soft_shadow(length(q - vec2<f32>(0.0, rk * 0.09)) - rk * 1.0, rk * 0.22, 0.60);
    out = over(out, vec3<f32>(0.0), sh);

    if (style == 1u) {
        // The main tuning dial: a rubber grip ring that turns, a spun metal centre and a finger dimple.
        let ring_in = rk * 0.80;
        if (r <= rk + 1.0) {
            // Moulded rubber grip: ribs that turn with the dial, catching the light on the upper left.
            let ribs = sin((th - ang) * 84.0);
            let facing = max(0.0, -dot(q / rk, LIGHT));
            var rubber = vec3<f32>(0.10, 0.105, 0.115) * (1.0 + 0.55 * ribs);
            rubber += vec3<f32>(0.16) * facing * smoothstep(ring_in, rk, r) * (0.5 + 0.5 * ribs);
            // The grip's rounded profile: darker at its inner and outer edges.
            let mid = (r - ring_in) / (rk - ring_in);
            rubber *= 0.55 + 0.45 * sin(clamp(mid, 0.0, 1.0) * PI);
            // A thin chrome bezel round the outside.
            let bezel = smoothstep(rk - 2.6 * s, rk - 1.2 * s, r);
            let chrome = vec3<f32>(0.55) + vec3<f32>(0.35) * -dot(normalize(q + vec2<f32>(1e-4)), LIGHT);
            rubber = mix(rubber, chrome, bezel);
            out = over(out, rubber, clamp(rk - r + 0.5, 0.0, 1.0));
        }
        if (r <= ring_in + 1.0) {
            var col = spun_metal(q, ring_in, tint, ang);
            // The chamfer where the metal meets the grip.
            let ch = smoothstep(ring_in - 3.0 * s, ring_in, r);
            col += vec3<f32>(ch * -dot(normalize(q + vec2<f32>(1e-4)), LIGHT) * 0.25);
            // The finger dimple, concave: lit on the side away from the light.
            let dimple_c = vec2<f32>(sin(ang), -cos(ang)) * ring_in * 0.62;
            let dq = q - dimple_c;
            let dr = rk * 0.13;
            let dl = length(dq);
            if (dl < dr) {
                let n = dq / dr;
                col = col * (0.82 + 0.30 * dot(n, LIGHT)) - vec3<f32>(0.04);
            }
            let rim = 1.0 - smoothstep(0.0, 1.5 * s, abs(dl - dr));
            col += vec3<f32>(rim * 0.12 * dot(normalize(dq + vec2<f32>(1e-4)), -LIGHT));
            out = over(out, col, clamp(ring_in - r + 0.5, 0.0, 1.0));
        }
        return out;
    }

    if (style == 2u) {
        // A selector: a bar ("chicken-head") pointer on a round base.
        let base_r = rk * 0.66;
        if (r <= base_r + 1.0) {
            let col = spun_metal(q, base_r, tint * 0.55, 0.0);
            out = over(out, col, clamp(base_r - r + 0.5, 0.0, 1.0));
        }
        let qr = rot(q, -ang);
        let bar = sd_box(qr - vec2<f32>(0.0, -rk * 0.12), vec2<f32>(rk * 0.20, rk * 0.88), rk * 0.18);
        let bar_sh = soft_shadow(sd_box(qr - vec2<f32>(0.0, -rk * 0.12) - rot(vec2<f32>(0.0, rk * 0.08), -ang), vec2<f32>(rk * 0.20, rk * 0.88), rk * 0.18), rk * 0.16, 0.5);
        out = over(out, vec3<f32>(0.0), bar_sh);
        if (bar < 1.0) {
            let shade = 0.72 + 0.28 * (-qr.x / (rk * 0.20)) * 0.5;
            var col = tint * 0.36 * shade + vec3<f32>(0.03);
            // A ridge along the bar.
            col += vec3<f32>(0.08) * (1.0 - smoothstep(0.0, rk * 0.06, abs(qr.x)));
            // The pointer stripe.
            let stripe = 1.0 - smoothstep(0.6 * s, 1.6 * s, abs(qr.x));
            let on_tip = smoothstep(-rk * 0.55, -rk * 0.62, qr.y);
            col = mix(col, vec3<f32>(0.95), stripe * on_tip);
            out = over(out, col, clamp(0.5 - bar, 0.0, 1.0));
        }
        return out;
    }

    // A small knob: a knurled skirt that turns with the value, a spun cap and a pointer line.
    if (r <= rk + 1.0) {
        let knurl = sin((th - ang) * 48.0);
        var skirt = tint * 0.42 * (1.0 + 0.22 * knurl);
        skirt += vec3<f32>(0.12) * max(0.0, -dot(q / rk, LIGHT));
        let edge = 1.0 - smoothstep(rk - 1.5 * s, rk, r);
        skirt *= 0.65 + 0.35 * edge;
        out = over(out, skirt, clamp(rk - r + 0.5, 0.0, 1.0));
    }
    let rc = rk * 0.80;
    if (r <= rc + 1.0) {
        var col = spun_metal(q, rc, tint, ang);
        let ch = smoothstep(rc - 2.5 * s, rc, r);
        col += vec3<f32>(ch * -dot(normalize(q + vec2<f32>(1e-4)), LIGHT) * 0.30);
        // The pointer: a painted line.
        let dir = vec2<f32>(sin(ang), -cos(ang));
        let ld = seg_dist(q, dir * rc * 0.30, dir * rc * 0.92);
        let lw = max(rk * 0.055, 1.2 * s);
        let cov = clamp(lw - ld + 0.5, 0.0, 1.0);
        col = mix(col, vec3<f32>(0.0), clamp(lw * 1.6 - ld, 0.0, 1.0) * 0.25);
        col = mix(col, mix(vec3<f32>(0.97), w.c0.rgb, 0.15), cov);
        // Hover or drag: a faint rim of the accent colour.
        col += w.c0.rgb * w.p.z * 0.10 * smoothstep(rc - 3.0 * s, rc, r);
        out = over(out, col, clamp(rc - r + 0.5, 0.0, 1.0));
    }
    return out;
}

// MARK: Buttons

fn button(w: Widget, p: vec2<f32>) -> vec4<f32> {
    let s = g.screen.z;
    let pressed = w.p.x;
    let lit = w.p.y;
    let style = u32(w.p.z + 0.5);
    let rad = w.p.w;
    let half = w.rect.zw * 0.5;
    var out = vec4<f32>(0.0);
    let elev = (1.0 - pressed) * 2.2 * s + 0.6 * s;
    // The shadow, shorter when the button is down.
    let sd = sd_box(p - half - vec2<f32>(0.0, elev), half - vec2<f32>(0.5 * s), rad);
    out = over(out, vec3<f32>(0.0), soft_shadow(sd, elev * 1.8 + 1.5 * s, 0.55));
    // The cap moves down when pressed.
    let cp = p - half - vec2<f32>(0.0, pressed * 1.2 * s);
    let d = sd_box(cp, half - vec2<f32>(1.0 * s), rad);
    if (d > 1.0) {
        return out;
    }
    var col = w.c1.rgb;
    if (style == 1u) {
        // An illuminated cap: the light comes through the plastic.
        col = mix(col, w.c0.rgb * 0.95, lit * 0.85);
    }
    let ty = (cp.y + half.y) / max(w.rect.w, 1.0);
    col *= 1.12 - 0.26 * ty;
    col *= 1.0 - 0.12 * pressed;
    // Gloss on the upper part of the cap.
    col += vec3<f32>(0.05) * (1.0 - smoothstep(0.08, 0.5, ty)) * (1.0 - pressed);
    // Bevel: lit top-left edge, shaded bottom-right edge.
    let dir = normalize(cp / half + vec2<f32>(1e-4));
    let rim = 1.0 - smoothstep(0.0, 2.4 * s, -d);
    col += vec3<f32>(rim * -dot(dir, LIGHT) * 0.22);
    if (style == 0u) {
        // The indicator: a small lamp strip near the top of the cap.
        let lc = vec2<f32>(0.0, -half.y + max(5.0 * s, w.rect.w * 0.20));
        let ld = sd_box(cp - lc, vec2<f32>(min(half.x * 0.40, 14.0 * s), 1.4 * s), 1.4 * s);
        let on_col = mix(w.c0.rgb, vec3<f32>(1.0), 0.35 * lit);
        let off_col = mix(col * 0.45, w.c0.rgb * 0.25, 0.4);
        let cov = clamp(0.5 - ld, 0.0, 1.0);
        col = mix(col, mix(off_col, on_col, lit), cov);
        col += w.c0.rgb * lit * 0.35 * exp(-max(ld, 0.0) / (3.0 * s));
    }
    if (style == 1u) {
        col += w.c0.rgb * lit * 0.25 * (1.0 - smoothstep(0.0, half.y, abs(cp.y)));
    }
    out = over(out, col, clamp(0.5 - d, 0.0, 1.0));
    return out;
}

// MARK: Faders

fn fader(w: Widget, p: vec2<f32>) -> vec4<f32> {
    let s = g.screen.z;
    let vertical = w.p.y > 0.5;
    // Work in a frame where the fader runs along x.
    var q = p;
    var size = w.rect.zw;
    if (vertical) {
        q = vec2<f32>(w.rect.w - p.y, p.x);
        size = w.rect.wz;
    }
    var out = vec4<f32>(0.0);
    let cap_w = size.y * 0.52;
    let cap_h = size.y * 0.94;
    let x0 = cap_w * 0.5;
    let x1 = size.x - cap_w * 0.5;
    let cy = size.y * 0.5;
    let pos = mix(x0, x1, clamp(w.p.x, 0.0, 1.0));
    // Tick marks above and below the slot.
    for (var i = 0; i <= 10; i++) {
        let tx = mix(x0, x1, f32(i) / 10.0);
        let major = select(0.55, 1.0, i % 5 == 0);
        let tl = size.y * 0.16 * major;
        let d1 = seg_dist(q, vec2<f32>(tx, cy - size.y * 0.30 - tl), vec2<f32>(tx, cy - size.y * 0.30));
        let d2 = seg_dist(q, vec2<f32>(tx, cy + size.y * 0.30), vec2<f32>(tx, cy + size.y * 0.30 + tl));
        let cov = clamp(0.7 * s - min(d1, d2) + 0.5, 0.0, 1.0);
        out = over(out, w.c2.rgb, cov * 0.55);
    }
    // The slot: a dark recess with an inner shadow.
    let slot_h = max(size.y * 0.14, 3.0 * s);
    let sd = sd_box(q - vec2<f32>(size.x * 0.5, cy), vec2<f32>((x1 - x0) * 0.5 + slot_h * 0.5, slot_h * 0.5), slot_h * 0.5);
    if (sd < 1.0) {
        var col = vec3<f32>(0.02, 0.022, 0.028);
        col += vec3<f32>(0.10) * smoothstep(0.0, slot_h, q.y - cy + slot_h * 0.5) * 0.4;
        // The lit part of the slot, up to the cap.
        if (w.p.z > 0.5 && q.x <= pos) {
            let core = 1.0 - smoothstep(0.0, slot_h * 0.28, abs(q.y - cy));
            col = mix(col, w.c0.rgb, core * 0.9);
        }
        out = over(out, col, clamp(0.5 - sd, 0.0, 1.0));
    }
    // The cap: a shadow, then a moulded body with grip ridges and a centre line.
    let cq = q - vec2<f32>(pos, cy);
    let ch = sd_box(cq - vec2<f32>(1.2 * s, 2.4 * s), vec2<f32>(cap_w * 0.5, cap_h * 0.5), 3.0 * s);
    out = over(out, vec3<f32>(0.0), soft_shadow(ch, 5.0 * s, 0.6));
    let cd = sd_box(cq, vec2<f32>(cap_w * 0.5, cap_h * 0.5), 3.0 * s);
    if (cd < 1.0) {
        var col = w.c1.rgb * (1.06 - 0.22 * (cq.y / cap_h + 0.5));
        let ridges = sin(cq.x / (cap_w * 0.5) * PI * 3.0);
        col *= 1.0 + 0.06 * ridges;
        col += vec3<f32>(0.05) * (1.0 - smoothstep(-cap_h * 0.5, -cap_h * 0.1, cq.y));
        let rim = 1.0 - smoothstep(0.0, 2.0 * s, -cd);
        col += vec3<f32>(rim * -dot(normalize(cq + vec2<f32>(1e-4)), vec2<f32>(LIGHT.x, LIGHT.y)) * 0.20);
        let line = 1.0 - smoothstep(0.5 * s, 1.3 * s, abs(cq.x));
        col = mix(col, mix(vec3<f32>(0.96), w.c0.rgb, 0.3), line);
        out = over(out, col, clamp(0.5 - cd, 0.0, 1.0));
    }
    return out;
}

// MARK: The S-meter

// Scale position (0–1) to needle angle: ±40° about the vertical.
fn meter_angle(v: f32) -> f32 {
    return (clamp(v, -0.05, 1.05) - 0.5) * 1.40;
}

fn meter(w: Widget, p: vec2<f32>) -> vec4<f32> {
    let s = g.screen.z;
    let half = w.rect.zw * 0.5;
    let d = sd_box(p - half, half, 5.0 * s);
    if (d > 0.5) {
        return vec4<f32>(0.0);
    }
    let pivot = vec2<f32>(half.x, w.rect.w * 1.28);
    let rarc = w.rect.w * 1.02;
    let q = p - pivot;
    let r = length(q);
    let th = angle_up(q);
    // A backlit face, brightest in the middle.
    let ctr = (p - vec2<f32>(half.x, w.rect.w * 0.55)) / w.rect.zw;
    var col = w.c1.rgb * (0.80 + 0.30 * exp(-dot(ctr, ctr) * 3.0));
    let ink = w.c2.rgb;
    // The scale arc, and the red arc over S9.
    let a_lo = meter_angle(0.0);
    let a_hi = meter_angle(1.0);
    let a_s9 = meter_angle(0.6);
    let on_arc = th >= a_lo && th <= a_hi;
    let arc = (1.0 - smoothstep(0.5 * s, 1.2 * s, abs(r - rarc))) * select(0.0, 1.0, on_arc);
    col = mix(col, ink, arc);
    let red_band = (1.0 - smoothstep(1.2 * s, 2.0 * s, abs(r - rarc - 3.5 * s))) * select(0.0, 1.0, th >= a_s9 && th <= a_hi);
    col = mix(col, w.c0.rgb, red_band);
    // Ticks: S1–S9 every unit (major on odd units), then every 10 dB to +60.
    for (var i = 0; i <= 14; i++) {
        var v: f32;
        var major = false;
        if (i <= 8) {
            v = f32(i) / 8.0 * 0.6;
            major = i % 2 == 0;
        } else {
            v = 0.6 + f32(i - 8) / 6.0 * 0.4;
            major = (i - 8) % 2 == 0;
        }
        let a = meter_angle(v);
        let dir = vec2<f32>(sin(a), -cos(a));
        let len = select(5.0, 9.0, major) * s;
        let td = seg_dist(q, dir * rarc, dir * (rarc + len));
        let tcol = select(ink, w.c0.rgb, v > 0.6);
        col = mix(col, tcol, clamp(select(0.7, 1.1, major) * s - td + 0.5, 0.0, 1.0));
    }
    // The peak mark: a small triangle on the arc.
    let pa = meter_angle(w.p.y);
    let pd = abs(th - pa) * r;
    let pk = (1.0 - smoothstep(1.0 * s, 2.0 * s, pd)) * (1.0 - smoothstep(0.0, 4.0 * s, abs(r - rarc + 5.0 * s)));
    col = mix(col, w.c0.rgb, pk * 0.8);
    // The needle and its shadow.
    let na = meter_angle(w.p.x);
    let nd = vec2<f32>(sin(na), -cos(na));
    let tip = nd * (rarc + 11.0 * s);
    let base = nd * (w.rect.w * 0.36);
    let sh = seg_dist(q - vec2<f32>(2.5 * s, 2.0 * s), base, tip);
    col = mix(col, col * 0.62, (1.0 - smoothstep(0.0, 3.0 * s, sh)) * 0.6);
    let nl = seg_dist(q, base, tip);
    col = mix(col, vec3<f32>(0.10, 0.08, 0.08), clamp(0.9 * s - nl + 0.5, 0.0, 1.0));
    // Glass: a sheen across the top.
    col += vec3<f32>(0.10) * (1.0 - smoothstep(0.0, w.rect.w * 0.45, p.y)) * 0.6;
    // A darker rim, where the face meets the bezel.
    col *= 1.0 - 0.35 * (1.0 - smoothstep(0.0, 6.0 * s, -d));
    return vec4<f32>(col, 1.0) * clamp(0.5 - d, 0.0, 1.0);
}

// MARK: Seven-segment digits

fn segments(digit: u32) -> u32 {
    switch digit {
        case 0u: { return 0x3Fu; }
        case 1u: { return 0x06u; }
        case 2u: { return 0x5Bu; }
        case 3u: { return 0x4Fu; }
        case 4u: { return 0x66u; }
        case 5u: { return 0x6Du; }
        case 6u: { return 0x7Du; }
        case 7u: { return 0x07u; }
        case 8u: { return 0x7Fu; }
        case 9u: { return 0x6Fu; }
        case 11u: { return 0x40u; }
        default: { return 0u; }
    }
}

fn digit(w: Widget, p0: vec2<f32>) -> vec4<f32> {
    let wd = w.rect.z;
    let ht = w.rect.w;
    // Lean the digit forward a little.
    var p = p0;
    p.x += (p.y - ht * 0.5) * w.p.w;
    let t = wd * 0.15;
    let m = wd * 0.10;
    let xl = m + t * 0.5;
    let xr = wd - m - t * 0.5;
    let yt = t * 0.5 + m * 0.4;
    let yb = ht - t * 0.5 - m * 0.4;
    let ym = ht * 0.5;
    let gap = t * 0.55;
    var a = array<vec2<f32>, 7>(
        vec2<f32>(xl + gap, yt), vec2<f32>(xr, yt + gap), vec2<f32>(xr, ym + gap), vec2<f32>(xl + gap, yb),
        vec2<f32>(xl, ym + gap), vec2<f32>(xl, yt + gap), vec2<f32>(xl + gap, ym));
    var b = array<vec2<f32>, 7>(
        vec2<f32>(xr - gap, yt), vec2<f32>(xr, ym - gap), vec2<f32>(xr, yb - gap), vec2<f32>(xr - gap, yb),
        vec2<f32>(xl, yb - gap), vec2<f32>(xl, ym - gap), vec2<f32>(xr - gap, ym));
    let mask = segments(u32(w.p.x + 0.5));
    var lit_d = 1e9;
    var ghost_d = 1e9;
    for (var i = 0u; i < 7u; i++) {
        // Segments taper at their ends: a capsule with a slightly smaller radius near the tips.
        let dd = seg_dist(p, a[i], b[i]) - t * 0.5;
        if (((mask >> i) & 1u) == 1u) {
            lit_d = min(lit_d, dd);
        } else {
            ghost_d = min(ghost_d, dd);
        }
    }
    if (w.p.y > 0.5) {
        let dp = length(p - vec2<f32>(wd + m * 0.3, yb)) - t * 0.62;
        lit_d = min(lit_d, dp);
    }
    let bright = w.p.z;
    var out = vec4<f32>(0.0);
    // Unlit segments show faintly, as on a real vacuum-fluorescent display.
    out = over(out, w.c1.rgb, clamp(0.5 - ghost_d, 0.0, 1.0) * w.c1.a);
    let glow = exp(-max(lit_d, 0.0) / (t * 0.9)) * 0.55 * bright;
    out = over(out, w.c0.rgb, glow);
    let core = mix(w.c0.rgb, vec3<f32>(1.0), 0.30);
    out = over(out, mix(w.c0.rgb, core, smoothstep(0.0, -t * 0.35, lit_d)), clamp(0.5 - lit_d, 0.0, 1.0) * bright);
    return out;
}

// MARK: Lamps and screws

fn lamp(w: Widget, p: vec2<f32>) -> vec4<f32> {
    let c = w.rect.zw * 0.5;
    let q = p - c;
    let r = min(w.rect.z, w.rect.w) * 0.5;
    let d = length(q) - r;
    let on = w.p.x;
    var out = vec4<f32>(0.0);
    out = over(out, w.c0.rgb, exp(-max(d, 0.0) / (r * 0.9)) * 0.65 * on);
    if (d > 1.0) {
        return out;
    }
    var col = mix(w.c0.rgb * 0.16 + vec3<f32>(0.03), w.c0.rgb, on);
    // A hot centre when lit, a dome highlight always.
    col += vec3<f32>(1.0) * on * 0.45 * exp(-dot(q, q) / (r * r * 0.25));
    let hl = q - vec2<f32>(-0.35, -0.40) * r;
    col += vec3<f32>(0.55) * exp(-dot(hl, hl) / (r * r * 0.06));
    col *= 0.75 + 0.25 * (1.0 - smoothstep(r * 0.6, r, length(q)));
    out = over(out, col, clamp(0.5 - d, 0.0, 1.0));
    return out;
}

fn screw(w: Widget, p: vec2<f32>) -> vec4<f32> {
    let s = g.screen.z;
    let c = w.rect.zw * 0.5;
    let q = p - c;
    let r = min(w.rect.z, w.rect.w) * 0.5 - 1.0 * s;
    let d = length(q) - r;
    var out = vec4<f32>(0.0);
    out = over(out, vec3<f32>(0.0), soft_shadow(length(q - vec2<f32>(0.0, 1.2 * s)) - r, 2.0 * s, 0.5));
    if (d > 1.0) {
        return out;
    }
    var col = spun_metal(q, r, w.c1.rgb * 0.9, 0.0);
    let a = f32(w.kind.z % 360u) * PI / 180.0;
    let qr = rot(q, a);
    let slot = min(sd_box(qr, vec2<f32>(r * 0.62, r * 0.12), r * 0.08), sd_box(qr, vec2<f32>(r * 0.12, r * 0.62), r * 0.08));
    col = mix(col, vec3<f32>(0.06), clamp(0.5 - slot, 0.0, 1.0) * 0.85);
    col += vec3<f32>((1.0 - smoothstep(0.0, 1.2 * s, -d)) * -dot(normalize(q + vec2<f32>(1e-4)), LIGHT) * 0.25);
    out = over(out, col, clamp(0.5 - d, 0.0, 1.0));
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let w = widgets[in.index];
    let p = in.local;
    var c: vec4<f32>;
    switch w.kind.x {
        case 0u: { c = panel(w, p); }
        case 1u: { c = well(w, p); }
        case 2u: { c = knob(w, p); }
        case 3u: { c = button(w, p); }
        case 4u: { c = fader(w, p); }
        case 5u: { c = meter(w, p); }
        case 6u: { c = digit(w, p); }
        case 7u: { c = lamp(w, p); }
        case 8u: { c = screw(w, p); }
        case 9u: { c = groove(w, p); }
        default: { c = vec4<f32>(0.0); }
    }
    // Dither against banding in the soft gradients.
    let n = (hash12(in.pos.xy) - 0.5) / LEVELS;
    return vec4<f32>(c.rgb + vec3<f32>(n) * c.a, c.a);
}

// Output levels per channel: 255, or 1023 on a 10-bit display (set when the pipeline is made).
override LEVELS: f32 = 255.0;

// MARK: The cached faceplate

@group(1) @binding(0) var cache: texture_2d<f32>;

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    return vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

// The faceplate (panels, wells, grooves, screws) changes only with the layout or the theme, so it
// is drawn once into a texture and copied each frame.
@fragment
fn fs_blit(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(cache, vec2<i32>(i32(pos.x), i32(pos.y)), 0);
}
