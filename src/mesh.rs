/// Cut positions clamped to `0..=1`, sorted, deduplicated, with both ends added.
fn normalised_cuts(cuts: &[f32]) -> Vec<f32> {
    let mut out: Vec<f32> = cuts
        .iter()
        .copied()
        .chain([0.0, 1.0])
        .map(|c| c.clamp(0.0, 1.0))
        .collect();
    out.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    out.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
    out
}

/// How far inside its span a quad samples the colour field, so it lands on its own side of a step.
pub const FIELD_SAMPLE_INSET: f32 = 1e-3;

/// Build the outer shell of a frustum, cut into a grid and painted from a colour field.
///
/// Both quads are CCW viewed from outside the base, corners `[0] = (u=0, v=1)`, `[1] = (1, 1)`,
/// `[2] = (1, 0)`, `[3] = (0, 0)`. The cuts are a sampling rate for the field, shared between
/// adjacent faces to avoid T-junctions. `color_at(u, v, w)` returns linear RGBA.
pub fn graded_frustum_shell_mesh(
    base: [[f32; 3]; 4],
    top: [[f32; 3]; 4],
    u_cuts: &[f32],
    v_cuts: &[f32],
    w_cuts: &[f32],
    color_at: impl Fn(f32, f32, f32) -> [f32; 4],
) -> bevy::mesh::Mesh {
    let us = normalised_cuts(u_cuts);
    let vs = normalised_cuts(v_cuts);
    let ws = normalised_cuts(w_cuts);
    let nu = us.len() - 1;
    let nv = vs.len() - 1;

    let face_point = |q: &[[f32; 3]; 4], u: f32, v: f32| {
        let p = |i: usize| bevy::math::Vec3::from(q[i]);
        p(3).lerp(p(2), u).lerp(p(0).lerp(p(1), u), v)
    };
    let at = |u: f32, v: f32, w: f32| face_point(&base, u, v).lerp(face_point(&top, u, v), w);
    let stepped_in = |a: f32, b: f32| {
        (
            a + (b - a) * FIELD_SAMPLE_INSET,
            b - (b - a) * FIELD_SAMPLE_INSET,
        )
    };

    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    let mut uvs: Vec<[f32; 2]> = Vec::new();
    let mut colors: Vec<[f32; 4]> = Vec::new();

    // Each triangle gets its own normal, so a degenerate one cannot affect its neighbour.
    let mut push_quad = |p: [bevy::math::Vec3; 4], uv: [[f32; 2]; 4], c: [[f32; 4]; 4]| {
        for tri in [[0usize, 1, 2], [0, 2, 3]] {
            let a = p[tri[0]];
            let b = p[tri[1]];
            let d = p[tri[2]];
            // An untapered side is degenerate and would normalise to NaN.
            let n = (b - a)
                .cross(d - a)
                .try_normalize()
                .unwrap_or(bevy::math::Vec3::Z)
                .to_array();
            for i in tri {
                positions.push(p[i].to_array());
                normals.push(n);
                uvs.push(uv[i]);
                colors.push(c[i]);
            }
        }
    };

    // The two caps; the far cap winds in reverse.
    for j in 0..nv {
        for i in 0..nu {
            let (u0, u1) = (us[i], us[i + 1]);
            let (v0, v1) = (vs[j], vs[j + 1]);
            let (su0, su1) = stepped_in(u0, u1);
            let (sv0, sv1) = stepped_in(v0, v1);
            let corners = [(u0, v1), (u1, v1), (u1, v0), (u0, v0)];
            let samples = [(su0, sv1), (su1, sv1), (su1, sv0), (su0, sv0)];
            for (w, reversed) in [(0.0, false), (1.0, true)] {
                let mut points = corners.map(|(u, v)| at(u, v, w));
                let mut uv = corners.map(|(u, v)| [u, v]);
                let mut corner_colors = samples.map(|(u, v)| color_at(u, v, w));
                if reversed {
                    points.reverse();
                    uv.reverse();
                    corner_colors.reverse();
                }
                push_quad(points, uv, corner_colors);
            }
        }
    }

    // The four sides as one ring, preserving outward winding, each cut again along `w`.
    let mut ring = Vec::new();
    for i in 0..nu {
        ring.push(((us[i], 1.0), (us[i + 1], 1.0)));
    }
    for j in (0..nv).rev() {
        ring.push(((1.0, vs[j + 1]), (1.0, vs[j])));
    }
    for i in (0..nu).rev() {
        ring.push(((us[i + 1], 0.0), (us[i], 0.0)));
    }
    for j in 0..nv {
        ring.push(((0.0, vs[j]), (0.0, vs[j + 1])));
    }
    for ((ua, va), (ub, vb)) in ring {
        let (sample_ua, sample_ub) = stepped_in(ua, ub);
        let (sample_va, sample_vb) = stepped_in(va, vb);
        for k in 0..ws.len() - 1 {
            let (w0, w1) = (ws[k], ws[k + 1]);
            push_quad(
                [
                    at(ua, va, w0),
                    at(ua, va, w1),
                    at(ub, vb, w1),
                    at(ub, vb, w0),
                ],
                [[ua, va], [ua, va], [ub, vb], [ub, vb]],
                [
                    color_at(sample_ua, sample_va, w0),
                    color_at(sample_ua, sample_va, w1),
                    color_at(sample_ub, sample_vb, w1),
                    color_at(sample_ub, sample_vb, w0),
                ],
            );
        }
    }

    let indices: Vec<u32> = (0..positions.len() as u32).collect();

    let mut mesh = bevy::mesh::Mesh::new(
        bevy::mesh::PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    );
    mesh.insert_attribute(bevy::mesh::Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(bevy::mesh::Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(bevy::mesh::Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_attribute(bevy::mesh::Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(bevy::mesh::Indices::U32(indices));
    mesh
}
