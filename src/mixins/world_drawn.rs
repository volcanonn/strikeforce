fn world_drawn(world: &mut WorldDrawn<'_>) {
    if world.size[0] == 0 || world.size[1] == 0 || world.depth_size != world.size {
        return;
    }
    let (light_level, casings) = mod_strikeforce::snapshot_world_casings();
    let world_grenades = mod_strikeforce::snapshot_world_grenades();
    let smoke_clouds = mod_strikeforce::snapshot_smoke_clouds();
    let laser_fx = mod_strikeforce::snapshot_laser_world_fx();
    if casings.is_empty()
        && world_grenades.is_empty()
        && smoke_clouds.is_empty()
        && laser_fx.is_none()
    {
        return;
    }

    const SHADER_WGSL: &str = r#"
struct Uniforms {
    mvp: mat4x4<f32>,
    model: mat4x4<f32>,
    light_info: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(1) @binding(0) var t_diffuse: texture_2d<f32>;
@group(1) @binding(1) var s_diffuse: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
};

@vertex
fn vs_main(v: VsIn) -> VsOut {
    var out: VsOut;
    out.clip_pos = u.mvp * vec4<f32>(v.pos, 1.0);
    out.normal = normalize((u.model * vec4<f32>(v.normal, 0.0)).xyz);
    out.uv = v.uv;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // Emissive world-space laser beam / dot mode (`u.light_info.z > 0.5`): bright unlit RGB glow!
    if (u.light_info.z > 0.5) {
        let rgb = vec3<f32>(u.light_info.x, u.light_info.y, u.light_info.w);
        return vec4<f32>(rgb, 0.90);
    }
    let tex = textureSample(t_diffuse, s_diffuse, in.uv);
    // Volumetric smoke mode (`u.light_info.y > 0.001`): soft cloud alpha blending with gentle ambient shading.
    if (u.light_info.y > 0.001) {
        let a = tex.a * u.light_info.y;
        if (a < 0.02) {
            discard;
        }
        let shade = clamp(0.42 + 0.58 * u.light_info.x, 0.35, 1.05);
        return vec4<f32>(tex.rgb * shade, a);
    }
    if (tex.a < 0.1) {
        discard;
    }
    let light_dir = normalize(vec3<f32>(0.38, 0.82, 0.42));
    let n = normalize(in.normal);
    let ndl = max(dot(n, light_dir), 0.0);
    let hemi = 0.28 + 0.16 * n.y;
    let shade = clamp(hemi + ndl * 0.62, 0.22, 1.05) * u.light_info.x;
    return vec4<f32>(tex.rgb * shade, tex.a);
}
"#;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DrawUniforms {
        mvp: [[f32; 4]; 4],
        model: [[f32; 4]; 4],
        light_info: [f32; 4],
    }

    struct CasingGpu {
        color_format: wgpu::TextureFormat,
        pipeline: wgpu::RenderPipeline,
        uniform_bgl: wgpu::BindGroupLayout,
        vbuf: wgpu::Buffer,
        ibuf: wgpu::Buffer,
        index_count: u32,
        molotov_vbuf: wgpu::Buffer,
        molotov_ibuf: wgpu::Buffer,
        molotov_index_count: u32,
        rocket_vbuf: wgpu::Buffer,
        rocket_ibuf: wgpu::Buffer,
        rocket_index_count: u32,
        puff_vbuf: wgpu::Buffer,
        puff_ibuf: wgpu::Buffer,
        puff_index_count: u32,
        brass_bg: wgpu::BindGroup,
        shell_bg: wgpu::BindGroup,
        frag_bg: wgpu::BindGroup,
        stun_bg: wgpu::BindGroup,
        smoke_bg: wgpu::BindGroup,
        decoy_bg: wgpu::BindGroup,
        molotov_bg: wgpu::BindGroup,
        rocket_bg: wgpu::BindGroup,
        puff_bg: wgpu::BindGroup,
        uniform_slots: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    }

    static GPU: ::std::sync::OnceLock<::std::sync::Mutex<Option<CasingGpu>>> =
        ::std::sync::OnceLock::new();

    fn create_rgba_bg(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bgl: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        w: u32,
        h: u32,
        rgba: &[u8],
    ) -> wgpu::BindGroup {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("strikeforce_casing_tex"),
            size: wgpu::Extent3d {
                width: w.max(1),
                height: h.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * w.max(1)),
                rows_per_image: Some(h.max(1)),
            },
            wgpu::Extent3d {
                width: w.max(1),
                height: h.max(1),
                depth_or_array_layers: 1,
            },
        );
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("strikeforce_casing_tex_bg"),
            layout: bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    }

    let mut guard = GPU
        .get_or_init(|| ::std::sync::Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let needs_init = match guard.as_ref() {
        None => true,
        Some(g) => g.color_format != world.color_format,
    };

    if needs_init {
        let shader = world
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("strikeforce_world_casing_shader"),
                source: wgpu::ShaderSource::Wgsl(SHADER_WGSL.into()),
            });
        let uniform_bgl =
            world
                .device
                .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("strikeforce_casing_uniform_bgl"),
                    entries: &[wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    }],
                });
        let texture_bgl =
            world
                .device
                .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("strikeforce_casing_tex_bgl"),
                    entries: &[
                        wgpu::BindGroupLayoutEntry {
                            binding: 0,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Texture {
                                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                                view_dimension: wgpu::TextureViewDimension::D2,
                                multisampled: false,
                            },
                            count: None,
                        },
                        wgpu::BindGroupLayoutEntry {
                            binding: 1,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                            count: None,
                        },
                    ],
                });
        let sampler = world.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("strikeforce_casing_sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let pipeline_layout =
            world
                .device
                .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("strikeforce_world_casing_layout"),
                    bind_group_layouts: &[Some(&uniform_bgl), Some(&texture_bgl)],
                    immediate_size: 0,
                });
        let pipeline = world
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("strikeforce_world_casing_pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: ::std::mem::size_of::<
                            mod_strikeforce::render::mesh::GpuVertex,
                        >() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![
                            0 => Float32x3,
                            1 => Float32x3,
                            2 => Float32x2
                        ],
                    })],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                // Real world reversed-Z depth buffer (0 = far/sky, 1 = near) — pixel-perfect
                // occlusion behind grass blades, flowers, slabs, fences, blocks, and walls!
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: world.color_format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            });

        let (cas_verts, cas_indices) = mod_strikeforce::render::mesh::bake_bullet_casing();
        let vbuf = world.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("strikeforce_world_casing_vb"),
            size: (cas_verts.len()
                * ::std::mem::size_of::<mod_strikeforce::render::mesh::GpuVertex>())
                as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        world.queue.write_buffer(
            &vbuf,
            0,
            mod_strikeforce::render::mesh::bytes_of_slice(&cas_verts),
        );
        let ibuf = world.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("strikeforce_world_casing_ib"),
            size: (cas_indices.len() * 4) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        world.queue.write_buffer(
            &ibuf,
            0,
            mod_strikeforce::render::mesh::bytes_of_slice(&cas_indices),
        );
        let index_count = cas_indices.len() as u32;
        let (mol_verts, mol_indices) = mod_strikeforce::render::mesh::bake_molotov_bottle();
        let molotov_vbuf = world.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("strikeforce_world_molotov_vb"),
            size: (mol_verts.len()
                * ::std::mem::size_of::<mod_strikeforce::render::mesh::GpuVertex>())
                as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        world.queue.write_buffer(
            &molotov_vbuf,
            0,
            mod_strikeforce::render::mesh::bytes_of_slice(&mol_verts),
        );
        let molotov_ibuf = world.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("strikeforce_world_molotov_ib"),
            size: (mol_indices.len() * 4) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        world.queue.write_buffer(
            &molotov_ibuf,
            0,
            mod_strikeforce::render::mesh::bytes_of_slice(&mol_indices),
        );
        let molotov_index_count = mol_indices.len() as u32;
        let (rk_verts, rk_indices, rkw, rkh, rk_rgba) =
            mod_strikeforce::render::mesh::bake_rpg_rocket_mesh_and_tex(&mod_strikeforce::registry());
        let rocket_vbuf = world.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("strikeforce_world_rocket_vb"),
            size: (rk_verts.len()
                * ::std::mem::size_of::<mod_strikeforce::render::mesh::GpuVertex>())
                .max(32) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        world.queue.write_buffer(
            &rocket_vbuf,
            0,
            mod_strikeforce::render::mesh::bytes_of_slice(&rk_verts),
        );
        let rocket_ibuf = world.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("strikeforce_world_rocket_ib"),
            size: (rk_indices.len() * 4).max(16) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        world.queue.write_buffer(
            &rocket_ibuf,
            0,
            mod_strikeforce::render::mesh::bytes_of_slice(&rk_indices),
        );
        let rocket_index_count = rk_indices.len() as u32;
        let rocket_bg = create_rgba_bg(
            world.device,
            world.queue,
            &texture_bgl,
            &sampler,
            rkw,
            rkh,
            &rk_rgba,
        );
        let (pf_verts, pf_indices) = mod_strikeforce::render::mesh::bake_billboard_quad();
        let puff_vbuf = world.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("strikeforce_smoke_puff_vb"),
            size: (pf_verts.len()
                * ::std::mem::size_of::<mod_strikeforce::render::mesh::GpuVertex>())
                as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        world.queue.write_buffer(
            &puff_vbuf,
            0,
            mod_strikeforce::render::mesh::bytes_of_slice(&pf_verts),
        );
        let puff_ibuf = world.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("strikeforce_smoke_puff_ib"),
            size: (pf_indices.len() * 4) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        world.queue.write_buffer(
            &puff_ibuf,
            0,
            mod_strikeforce::render::mesh::bytes_of_slice(&pf_indices),
        );
        let puff_index_count = pf_indices.len() as u32;
        let (bw, bh, brgba) = mod_strikeforce::render::mesh::casing_texture_rgba(false);
        let brass_bg = create_rgba_bg(world.device, world.queue, &texture_bgl, &sampler, bw, bh, &brgba);
        let (sw, sh, srgba) = mod_strikeforce::render::mesh::casing_texture_rgba(true);
        let shell_bg = create_rgba_bg(world.device, world.queue, &texture_bgl, &sampler, sw, sh, &srgba);
        let frag_bg = create_rgba_bg(world.device, world.queue, &texture_bgl, &sampler, 1, 1, &[76, 102, 54, 255]);
        let stun_bg = create_rgba_bg(world.device, world.queue, &texture_bgl, &sampler, 1, 1, &[168, 188, 210, 255]);
        let smoke_bg = create_rgba_bg(world.device, world.queue, &texture_bgl, &sampler, 1, 1, &[115, 134, 122, 255]);
        let decoy_bg = create_rgba_bg(world.device, world.queue, &texture_bgl, &sampler, 1, 1, &[164, 58, 52, 255]);
        let (mw, mh, mrgba) = mod_strikeforce::render::mesh::molotov_texture_rgba();
        let molotov_bg = create_rgba_bg(world.device, world.queue, &texture_bgl, &sampler, mw, mh, &mrgba);
        let puff_sampler = world.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("strikeforce_smoke_puff_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let (pw, ph, prgba) = mod_strikeforce::render::mesh::smoke_puff_rgba();
        let puff_bg = create_rgba_bg(world.device, world.queue, &texture_bgl, &puff_sampler, pw, ph, &prgba);

        *guard = Some(CasingGpu {
            color_format: world.color_format,
            pipeline,
            uniform_bgl,
            vbuf,
            ibuf,
            index_count,
            molotov_vbuf,
            molotov_ibuf,
            molotov_index_count,
            rocket_vbuf,
            rocket_ibuf,
            rocket_index_count,
            puff_vbuf,
            puff_ibuf,
            puff_index_count,
            brass_bg,
            shell_bg,
            frag_bg,
            stun_bg,
            smoke_bg,
            decoy_bg,
            molotov_bg,
            rocket_bg,
            puff_bg,
            uniform_slots: Vec::new(),
        });
    }

    let Some(gpu) = guard.as_mut() else {
        return;
    };
    if gpu.index_count == 0 {
        return;
    }

    const PUFFS_PER_SMOKE: usize = 44;
    let laser_slots = if laser_fx.is_some() { 4 } else { 0 };
    let total_objs =
        casings.len() + world_grenades.len() + smoke_clouds.len() * PUFFS_PER_SMOKE + laser_slots;
    while gpu.uniform_slots.len() < total_objs {
        let buf = world.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("strikeforce_casing_u"),
            size: ::std::mem::size_of::<DrawUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bg = world.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("strikeforce_casing_u_bg"),
            layout: &gpu.uniform_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buf.as_entire_binding(),
            }],
        });
        gpu.uniform_slots.push((buf, bg));
    }

    let light_info = [light_level, 0.0, 0.0, 0.0];
    let cam = world.camera;
    let vp = world.jittered;
    // Kind tag: 0 = brass casing, 1 = red shotgun shell, 2 = frag grenade, 3 = stun grenade
    let mut active_draws: Vec<(usize, u8)> = Vec::with_capacity(total_objs);
    for (i, &(wpos, rot, is_shotgun)) in casings.iter().enumerate() {
        let rel = glam::Vec3::new(
            (wpos[0] - cam.x) as f32,
            (wpos[1] - cam.y) as f32,
            (wpos[2] - cam.z) as f32,
        );
        if rel.length_squared() > 256.0 {
            continue;
        }
        let scale = if is_shotgun {
            glam::Vec3::new(1.55, 1.55, 1.45)
        } else {
            glam::Vec3::splat(1.0)
        };
        let model = Mat4::from_translation(rel)
            * Mat4::from_euler(glam::EulerRot::XYZ, rot[0], rot[1], rot[2])
            * Mat4::from_scale(scale);
        let u = DrawUniforms {
            mvp: (vp * model).to_cols_array_2d(),
            model: model.to_cols_array_2d(),
            light_info,
        };
        world.queue.write_buffer(
            &gpu.uniform_slots[i].0,
            0,
            mod_strikeforce::render::mesh::bytes_of_slice(&[u]),
        );
        active_draws.push((i, u8::from(is_shotgun)));
    }
    let gren_base = casings.len();
    for (j, &(wpos, rot, gren_kind)) in world_grenades.iter().enumerate() {
        let slot = gren_base + j;
        let rel = glam::Vec3::new(
            (wpos[0] - cam.x) as f32,
            (wpos[1] - cam.y) as f32,
            (wpos[2] - cam.z) as f32,
        );
        if rel.length_squared() > 25_600.0 {
            continue;
        }
        let (model, draw_kind, obj_light) = if gren_kind == 5 {
            // Real 3D TaC RPG-7 PG-7V warhead oriented dead-on along its flight trajectory!
            let m = Mat4::from_translation(rel)
                * Mat4::from_euler(glam::EulerRot::YXZ, rot[1], rot[0], rot[2])
                * Mat4::from_scale(glam::Vec3::splat(0.68));
            (m, 8u8, [light_level.max(0.85), 0.0, 0.0, 0.0])
        } else {
            let scale = match gren_kind {
                1 | 2 | 3 => glam::Vec3::new(4.2, 5.2, 7.2), // Stun / Smoke / Decoy canister
                4 => glam::Vec3::splat(1.15),                 // Genuine 3D Molotov bottle mesh
                _ => glam::Vec3::new(5.4, 5.4, 5.4),          // Frag sphere
            };
            let m = Mat4::from_translation(rel)
                * Mat4::from_euler(glam::EulerRot::XYZ, rot[0], rot[1], rot[2])
                * Mat4::from_scale(scale);
            (m, 2 + gren_kind, [light_level.max(0.45), 0.0, 0.0, 0.0])
        };
        let u = DrawUniforms {
            mvp: (vp * model).to_cols_array_2d(),
            model: model.to_cols_array_2d(),
            light_info: obj_light,
        };
        world.queue.write_buffer(
            &gpu.uniform_slots[slot].0,
            0,
            mod_strikeforce::render::mesh::bytes_of_slice(&[u]),
        );
        active_draws.push((slot, draw_kind));
    }

    // Custom large volumetric CS:GO smoke clouds (28 giant 2.2–3.1m billboard puffs per smoke grenade,
    // sorted back-to-front so alpha blending is clean and occluded by real walls via `world.depth`!).
    let mut puff_list: Vec<(f32, glam::Vec3, f32, f32, f32)> =
        Vec::with_capacity(smoke_clouds.len() * PUFFS_PER_SMOKE);
    for &(center, age_s, max_s) in &smoke_clouds {
        let bloom = (age_s / 0.85).clamp(0.0, 1.0);
        let bloom_ease = 1.0 - (1.0 - bloom) * (1.0 - bloom);
        let fade_out = ((max_s - age_s) / 2.2).clamp(0.0, 1.0);
        let alpha = (bloom_ease * fade_out).clamp(0.0, 1.0);
        if alpha < 0.02 {
            continue;
        }
        let base_rel = glam::Vec3::new(
            (center[0] - cam.x) as f32,
            (center[1] - cam.y) as f32,
            (center[2] - cam.z) as f32,
        );
        if base_rel.length_squared() > 14_400.0 {
            continue;
        }
        for k in 0..PUFFS_PER_SMOKE {
            let kf = k as f32;
            // Dense 44-puff golden-angle hemisphere dome (~7m wide × 4.5m tall, completely opaque CS:GO smoke wall!)
            let frac = (kf + 0.5) / (PUFFS_PER_SMOKE as f32);
            let angle = kf * 2.399_963_2 + age_s * (0.05 + (k % 3) as f32 * 0.02);
            let ring_r = frac.sqrt() * 3.35 * (0.25 + 0.75 * bloom_ease);
            let y_h = (0.45 + (1.0 - frac) * 2.95 + ((kf * 1.7 + age_s * 0.55).sin()) * 0.26)
                * (0.35 + 0.65 * bloom_ease);
            let offset = glam::Vec3::new(angle.cos() * ring_r, y_h, angle.sin() * ring_r);
            let pos = base_rel + offset;
            let dist_sq = pos.length_squared();
            if dist_sq < 0.04 {
                continue;
            }
            let size = (3.25 + ((k * 7) % 5) as f32 * 0.28) * (0.35 + 0.65 * bloom_ease);
            let spin = kf * 0.95 + age_s * (if k % 2 == 0 { 0.12 } else { -0.10 });
            puff_list.push((dist_sq, pos, size, spin, alpha));
        }
    }
    // Sort smoke puffs farthest-first so overlapping volumetric cloud puffs blend cleanly!
    puff_list.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(::std::cmp::Ordering::Equal));
    let puff_base = gren_base + world_grenades.len();
    for (p_idx, &(_, pos, size, spin, alpha)) in puff_list.iter().enumerate() {
        let slot = puff_base + p_idx;
        let to_cam = (-pos).normalize_or_zero();
        let ref_up = if to_cam.y.abs() > 0.96 {
            glam::Vec3::X
        } else {
            glam::Vec3::Y
        };
        let right = ref_up.cross(to_cam).normalize_or_zero();
        let up = to_cam.cross(right).normalize_or_zero();
        let bb = Mat4::from_cols(
            right.extend(0.0),
            up.extend(0.0),
            to_cam.extend(0.0),
            pos.extend(1.0),
        );
        let model = bb * Mat4::from_rotation_z(spin) * Mat4::from_scale(glam::Vec3::splat(size));
        let u = DrawUniforms {
            mvp: (vp * model).to_cols_array_2d(),
            model: model.to_cols_array_2d(),
            light_info: [light_level.max(0.55), alpha, 0.0, 0.0],
        };
        world.queue.write_buffer(
            &gpu.uniform_slots[slot].0,
            0,
            mod_strikeforce::render::mesh::bytes_of_slice(&[u]),
        );
        active_draws.push((slot, 7));
    }

    // World-space laser FX: optional scoped beam + crisp 3×3 pixel `+` star at the exact surface contact point
    // (1 brighter center pixel + 1 pixel up/down/left/right; omitted completely when laser touches nothing!).
    if let Some((scoped_beam, contact_star, rgb)) = laser_fx {
        let mut next_slot = puff_base + puff_list.len();
        if let Some((start, end)) = scoped_beam
            && next_slot < gpu.uniform_slots.len()
        {
            let p0 = glam::Vec3::new(
                (start[0] - cam.x) as f32,
                (start[1] - cam.y) as f32,
                (start[2] - cam.z) as f32,
            );
            let p1 = glam::Vec3::new(
                (end[0] - cam.x) as f32,
                (end[1] - cam.y) as f32,
                (end[2] - cam.z) as f32,
            );
            let delta = p1 - p0;
            let len = delta.length();
            if len > 0.05 {
                let dir = delta / len;
                let ref_up = if dir.y.abs() > 0.96 {
                    glam::Vec3::X
                } else {
                    glam::Vec3::Y
                };
                let right = dir.cross(ref_up).normalize_or_zero();
                let up = right.cross(dir).normalize_or_zero();
                let mid = (p0 + p1) * 0.5;
                // Casing unit box is `0.011 x 0.011 x 0.030` (Z-axis length = 0.030).
                let beam_rot = Mat4::from_cols(
                    right.extend(0.0),
                    up.extend(0.0),
                    dir.extend(0.0),
                    mid.extend(1.0),
                );
                let beam_model =
                    beam_rot * Mat4::from_scale(glam::Vec3::new(0.68, 0.68, len / 0.030));
                let u_beam = DrawUniforms {
                    mvp: (vp * beam_model).to_cols_array_2d(),
                    model: beam_model.to_cols_array_2d(),
                    light_info: [
                        (rgb[0] + 0.15).min(1.0),
                        (rgb[1] + 0.25).min(1.0),
                        1.0,
                        (rgb[2] + 0.15).min(1.0),
                    ],
                };
                world.queue.write_buffer(
                    &gpu.uniform_slots[next_slot].0,
                    0,
                    mod_strikeforce::render::mesh::bytes_of_slice(&[u_beam]),
                );
                active_draws.push((next_slot, 0));
                next_slot += 1;
            }
        }

        // 3×3 pixel `+` star ONLY when the laser touches a real surface (horizontal 3px + vertical 3px + brighter center 1px).
        if let Some(hit_pt) = contact_star
            && next_slot + 2 < gpu.uniform_slots.len()
        {
            let p_rel = glam::Vec3::new(
                (hit_pt[0] - cam.x) as f32,
                (hit_pt[1] - cam.y) as f32,
                (hit_pt[2] - cam.z) as f32,
            );
            let dist = p_rel.length();
            if dist > 0.12 {
                let to_cam = -p_rel / dist;
                let ref_up = if to_cam.y.abs() > 0.96 {
                    glam::Vec3::X
                } else {
                    glam::Vec3::Y
                };
                let right = to_cam.cross(ref_up).normalize_or_zero();
                let up = right.cross(to_cam).normalize_or_zero();
                let center = p_rel + to_cam * 0.016;
                // Crisp 1-pixel world size that scales gently with distance so the 3×3 `+` star stays sharp up close & scoped!
                let px = (0.011 + dist * 0.0014).clamp(0.011, 0.065);
                // Unit box is `0.011 x 0.011 x 0.030`: flatten Z razor-thin (`0.002`) so it's a flat pixel star, never a 3D box!
                let sx = px / 0.011;
                let sy = px / 0.011;
                let sz = 0.002 / 0.030;
                let basis = Mat4::from_cols(
                    right.extend(0.0),
                    up.extend(0.0),
                    to_cam.extend(0.0),
                    center.extend(1.0),
                );
                let arm_light = [
                    (rgb[0] + 0.12).min(1.0),
                    (rgb[1] + 0.12).min(1.0),
                    1.0,
                    (rgb[2] + 0.12).min(1.0),
                ];
                let core_light = [
                    (rgb[0] + 0.62).min(1.0),
                    (rgb[1] + 0.62).min(1.0),
                    1.0,
                    (rgb[2] + 0.62).min(1.0),
                ];

                // 1. Horizontal 3-pixel bar (left + center + right)
                let h_model = basis * Mat4::from_scale(glam::Vec3::new(sx * 3.0, sy, sz));
                let u_h = DrawUniforms {
                    mvp: (vp * h_model).to_cols_array_2d(),
                    model: h_model.to_cols_array_2d(),
                    light_info: arm_light,
                };
                world.queue.write_buffer(
                    &gpu.uniform_slots[next_slot].0,
                    0,
                    mod_strikeforce::render::mesh::bytes_of_slice(&[u_h]),
                );
                active_draws.push((next_slot, 0));

                // 2. Vertical 3-pixel bar (up + center + down)
                let v_model = basis * Mat4::from_scale(glam::Vec3::new(sx, sy * 3.0, sz));
                let u_v = DrawUniforms {
                    mvp: (vp * v_model).to_cols_array_2d(),
                    model: v_model.to_cols_array_2d(),
                    light_info: arm_light,
                };
                world.queue.write_buffer(
                    &gpu.uniform_slots[next_slot + 1].0,
                    0,
                    mod_strikeforce::render::mesh::bytes_of_slice(&[u_v]),
                );
                active_draws.push((next_slot + 1, 0));

                // 3. Brighter 1×1 center pixel nudged slightly forward so there is zero Z-fighting
                let c_basis = Mat4::from_cols(
                    right.extend(0.0),
                    up.extend(0.0),
                    to_cam.extend(0.0),
                    (center + to_cam * 0.0025).extend(1.0),
                );
                let c_model = c_basis * Mat4::from_scale(glam::Vec3::new(sx, sy, sz));
                let u_c = DrawUniforms {
                    mvp: (vp * c_model).to_cols_array_2d(),
                    model: c_model.to_cols_array_2d(),
                    light_info: core_light,
                };
                world.queue.write_buffer(
                    &gpu.uniform_slots[next_slot + 2].0,
                    0,
                    mod_strikeforce::render::mesh::bytes_of_slice(&[u_c]),
                );
                active_draws.push((next_slot + 2, 0));
            }
        }
    }

    if active_draws.is_empty() {
        return;
    }

    let mut pass = world.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("strikeforce_world_casings"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: world.color_view,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: world.depth,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });

    pass.set_pipeline(&gpu.pipeline);
    for (slot, kind) in active_draws {
        pass.set_bind_group(0, &gpu.uniform_slots[slot].1, &[]);
        if kind == 6 {
            pass.set_vertex_buffer(0, gpu.molotov_vbuf.slice(..));
            pass.set_index_buffer(gpu.molotov_ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.set_bind_group(1, &gpu.molotov_bg, &[]);
            pass.draw_indexed(0..gpu.molotov_index_count, 0, 0..1);
        } else if kind == 8 {
            pass.set_vertex_buffer(0, gpu.rocket_vbuf.slice(..));
            pass.set_index_buffer(gpu.rocket_ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.set_bind_group(1, &gpu.rocket_bg, &[]);
            pass.draw_indexed(0..gpu.rocket_index_count, 0, 0..1);
        } else if kind == 7 {
            pass.set_vertex_buffer(0, gpu.puff_vbuf.slice(..));
            pass.set_index_buffer(gpu.puff_ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.set_bind_group(1, &gpu.puff_bg, &[]);
            pass.draw_indexed(0..gpu.puff_index_count, 0, 0..1);
        } else {
            pass.set_vertex_buffer(0, gpu.vbuf.slice(..));
            pass.set_index_buffer(gpu.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.set_bind_group(
                1,
                match kind {
                    1 => &gpu.shell_bg,
                    2 => &gpu.frag_bg,
                    3 => &gpu.stun_bg,
                    4 => &gpu.smoke_bg,
                    5 => &gpu.decoy_bg,
                    _ => &gpu.brass_bg,
                },
                &[],
            );
            pass.draw_indexed(0..gpu.index_count, 0, 0..1);
        }
    }
}
