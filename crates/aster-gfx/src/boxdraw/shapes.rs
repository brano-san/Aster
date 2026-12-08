use super::Mask;

pub(super) fn supported(code: u32) -> bool {
    matches!(code, 0x25A0..=0x25A2 | 0x25AA..=0x25AB | 0x25B2..=0x25C5 |
        0x25CB | 0x25CF | 0x25E2..=0x25E6 | 0x25EF | 0x25F8..=0x25FF)
}

pub(super) fn separator(m: &mut Mask, code: u32, light: f32) {
    let (w,h) = (m.w as f32,m.h as f32);
    match code {
        0xE0B4..=0xE0B7 => {
            let mirrored = code >= 0xE0B6;
            m.shade(|x,y| {
                let u = (if mirrored { w-x } else { x })/w;
                let v = y*2.0/h-1.0;
                let distance = (1.0-u*u-v*v)/(2.0*(u/w).hypot(2.0*v/h)).max(0.001);
                if code.is_multiple_of(2) { distance+0.5 } else { light+0.5-distance.abs() }
            });
        }
        0xE0B8..=0xE0BF => {
            let length = w.hypot(h);
            m.shade(|x,y| {
                let x = if matches!(code, 0xE0BA | 0xE0BB | 0xE0BE | 0xE0BF) { w-x } else { x };
                let y = if code >= 0xE0BC { h-y } else { y };
                let d = (w*y-h*x)/length;
                if code.is_multiple_of(2) { d+0.5 } else { light/2.0+0.5-d.abs() }
            });
        }
        _ => m.shade(|x,y| {
            let x = if code == 0xE0D4 { w-x } else { x };
            (0.25*h - (y-h/2.0).abs() + (w-x)*h/(4.0*w)) / (1.0+(h/(4.0*w)).powi(2)).sqrt()+0.5
        }),
    }
}

fn triangle_distance(x: f32, y: f32, points: [(f32,f32); 3]) -> f32 {
    let mut distance = f32::INFINITY;
    for i in 0..3 {
        let (ax,ay) = points[i];
        let (bx,by) = points[(i+1)%3];
        let (dx,dy) = (bx-ax,by-ay);
        distance = distance.min((dx*(y-ay)-dy*(x-ax))/dx.hypot(dy));
    }
    distance
}

pub(super) fn geometric(m: &mut Mask, code: u32, light: f32) {
    let (cx,cy) = (m.w as f32/2.0,m.h as f32/2.0);
    let scale = match code {
        0x25AA..=0x25AB | 0x25E6 => 0.45,
        0x25B4..=0x25B5 | 0x25B8..=0x25B9 | 0x25BE..=0x25BF | 0x25C2..=0x25C3 | 0x25FD..=0x25FE => 0.6,
        0x25FB..=0x25FC => 0.75,
        0x25EF => 1.0,
        _ => 0.90,
    };
    let r = cx.min(cy)*scale;
    let filled = matches!(code, 0x25A0 | 0x25AA | 0x25CF | 0x25E2..=0x25E5 | 0x25FC | 0x25FE)
        || (0x25B2..=0x25C5).contains(&code) && code.is_multiple_of(2);
    m.shade(|x,y| {
        let (x,y) = (x-cx,y-cy);
        let d = match code {
            0x25CB | 0x25CF | 0x25EF | 0x25E6 => r-x.hypot(y),
            0x25A2 => {
                let corner = r*0.3;
                let (dx,dy) = (x.abs()-r+corner,y.abs()-r+corner);
                corner-dx.max(0.0).hypot(dy.max(0.0))-dx.max(dy).min(0.0)
            }
            0x25B2..=0x25C5 => {
                let (x,y) = match code { 0x25B2..=0x25B5 => (x,y), 0x25B6..=0x25BB => (y,-x), 0x25BC..=0x25BF => (-x,-y), _ => (-y,x) };
                let half = if matches!(code, 0x25BA | 0x25BB | 0x25C4 | 0x25C5) { r*0.6 } else { r };
                triangle_distance(x,y,[(0.0,-r),(half,r),(-half,r)])
            }
            0x25E2..=0x25E5 | 0x25F8..=0x25FA | 0x25FF => {
                let x = if matches!(code,0x25E2 | 0x25E5 | 0x25F9 | 0x25FF) { -x } else { x };
                let y = if matches!(code,0x25E2 | 0x25E3 | 0x25FA | 0x25FF) { -y } else { y };
                triangle_distance(x,y,[(-r,-r),(r,-r),(-r,r)])
            }
            _ => r-x.abs().max(y.abs()),
        };
        if filled { d+0.5 } else { (d+0.5).min(light+0.5-d) }
    });
}
