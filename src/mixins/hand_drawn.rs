fn hand_drawn(hand: &mut HandDrawn<'_>) {
    if hand.size[0] == 0 || hand.size[1] == 0 {
        return;
    }

    const VIEWMODEL_SCALE: f32 = 0.65;
    const SHADER_WGSL: &str = r#"
struct Uniforms {
    mvp: mat4x4<f32>,
    model: mat4x4<f32>,
    light_info: vec4<f32>,
    tint: vec4<f32>,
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
    let tex = textureSample(t_diffuse, s_diffuse, in.uv);
    if (tex.a < 0.1) {
        discard;
    }
    if (u.light_info.y > 0.5) {
        if (u.tint.w > 0.5) {
            return vec4<f32>(tex.rgb * u.tint.rgb * 1.45, tex.a);
        }
        return vec4<f32>(tex.rgb * 1.35, tex.a);
    }
    // Crisp high-contrast lighting + gentle contrast curve so gunmetal, wood, and polymer pop cleanly.
    let light_dir = normalize(vec3<f32>(0.38, 0.82, 0.42));
    let n = normalize(in.normal);
    let ndl = max(dot(n, light_dir), 0.0);
    let hemi = 0.28 + 0.16 * n.y;
    let shade = clamp(hemi + ndl * 0.62, 0.20, 1.05) * u.light_info.x;
    let rich = pow(clamp(tex.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.22));
    return vec4<f32>(rich * shade, tex.a);
}
"#;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DrawUniforms {
        mvp: [[f32; 4]; 4],
        model: [[f32; 4]; 4],
        light_info: [f32; 4],
        tint: [f32; 4],
    }

    struct CachedMesh {
        vbuf: wgpu::Buffer,
        ibuf: wgpu::Buffer,
        submeshes: Vec<mod_strikeforce::render::mesh::BakedSubmesh>,
    }

    struct SmokeSpeck {
        world_pos: glam::DVec3,
        vel: glam::Vec3,
        age: f32,
        max_age: f32,
    }

    struct GpuState {
        pipeline: wgpu::RenderPipeline,
        translucent_pipeline: wgpu::RenderPipeline,
        color_format: wgpu::TextureFormat,
        uniform_bgl: wgpu::BindGroupLayout,
        texture_bgl: wgpu::BindGroupLayout,
        sampler: wgpu::Sampler,
        fallback_tex_bg: wgpu::BindGroup,
        arm_glove_tex_bg: wgpu::BindGroup,
        arm_bare_tex_bg: wgpu::BindGroup,
        arm_mesh: CachedMesh,
        right_arm_mesh: CachedMesh,
        left_arm_mesh: CachedMesh,
        flash_mesh: CachedMesh,
        flash_tex_bg: wgpu::BindGroup,
        red_dot_mesh: CachedMesh,
        red_dot_tex_bg: wgpu::BindGroup,
        laser_mesh: CachedMesh,
        laser_white_bg: wgpu::BindGroup,
        molotov_mesh: CachedMesh,
        molotov_tex_bg: wgpu::BindGroup,
        smoke_mesh: CachedMesh,
        smoke_tex_bg: wgpu::BindGroup,
        smokes: Vec<SmokeSpeck>,
        last_flash_seq: u32,
        depth_size: [u32; 2],
        depth_view: wgpu::TextureView,
        meshes: ::std::collections::HashMap<(u16, u16, u16), CachedMesh>,
        /// Nested `(pack_idx -> tex_ref -> Option<BindGroup>)` cache: zero per-frame String clones + negative caching!
        textures: ::std::collections::HashMap<u16, ::std::collections::HashMap<String, Option<wgpu::BindGroup>>>,
        uniform_slots: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
        last_frame: ::std::time::Instant,
    }

    fn create_depth_view(device: &wgpu::Device, size: [u32; 2]) -> wgpu::TextureView {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("strikeforce_depth"),
            size: wgpu::Extent3d {
                width: size[0].max(1),
                height: size[1].max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        tex.create_view(&wgpu::TextureViewDescriptor::default())
    }

    fn create_rgba_bg(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> wgpu::BindGroup {
        let size = wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        };
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("strikeforce_gun_tex"),
            size,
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
                bytes_per_row: Some(4 * width.max(1)),
                rows_per_image: Some(height.max(1)),
            },
            size,
        );
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("strikeforce_tex_bg"),
            layout,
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

    fn new_gpu(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        color_format: wgpu::TextureFormat,
        size: [u32; 2],
    ) -> GpuState {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("strikeforce_shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER_WGSL.into()),
        });
        let uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("strikeforce_uniform_bgl"),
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
        let texture_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("strikeforce_tex_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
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
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("strikeforce_pipeline_layout"),
            bind_group_layouts: &[Some(&uniform_bgl), Some(&texture_bgl)],
            immediate_size: 0,
        });
        let make_pipeline = |label: &'static str, depth_write: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: ::std::mem::size_of::<
                            mod_strikeforce::render::mesh::GpuVertex,
                        >() as wgpu::BufferAddress,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &[
                            wgpu::VertexAttribute {
                                offset: 0,
                                shader_location: 0,
                                format: wgpu::VertexFormat::Float32x3,
                            },
                            wgpu::VertexAttribute {
                                offset: 12,
                                shader_location: 1,
                                format: wgpu::VertexFormat::Float32x3,
                            },
                            wgpu::VertexAttribute {
                                offset: 24,
                                shader_location: 2,
                                format: wgpu::VertexFormat::Float32x2,
                            },
                        ],
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color_format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: Some(wgpu::Face::Back),
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(depth_write),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline = make_pipeline("strikeforce_pipeline", true);
        let translucent_pipeline = make_pipeline("strikeforce_translucent_pipeline", false);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("strikeforce_nearest_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let fallback_tex_bg =
            create_rgba_bg(device, queue, &texture_bgl, &sampler, 1, 1, &[90, 95, 102, 255]);
        let (gw, gh, glove_rgba) = mod_strikeforce::render::mesh::arm_texture_rgba(true);
        let arm_glove_tex_bg =
            create_rgba_bg(device, queue, &texture_bgl, &sampler, gw, gh, &glove_rgba);
        let (bw, bh, bare_rgba) = mod_strikeforce::render::mesh::arm_texture_rgba(false);
        let arm_bare_tex_bg =
            create_rgba_bg(device, queue, &texture_bgl, &sampler, bw, bh, &bare_rgba);
        let upload_simple_mesh = |label: &str,
                                  verts: &[mod_strikeforce::render::mesh::GpuVertex],
                                  indices: &[u32]|
         -> CachedMesh {
            let vbuf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: (::std::mem::size_of_val(verts)).max(32) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: true,
            });
            vbuf.slice(..(::std::mem::size_of_val(verts) as u64))
                .get_mapped_range_mut()
                .unwrap()
                .copy_from_slice(mod_strikeforce::render::mesh::bytes_of_slice(verts));
            vbuf.unmap();
            let ibuf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: (::std::mem::size_of_val(indices)).max(16) as u64,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: true,
            });
            ibuf.slice(..(::std::mem::size_of_val(indices) as u64))
                .get_mapped_range_mut()
                .unwrap()
                .copy_from_slice(mod_strikeforce::render::mesh::bytes_of_slice(indices));
            ibuf.unmap();
            CachedMesh {
                vbuf,
                ibuf,
                submeshes: vec![mod_strikeforce::render::mesh::BakedSubmesh {
                    index_start: 0,
                    index_count: indices.len() as u32,
                    texture_key: None,
                }],
            }
        };

        let (arm_verts, arm_indices) = mod_strikeforce::render::mesh::bake_tactical_arm();
        let arm_mesh = upload_simple_mesh("strikeforce_arm", &arm_verts, &arm_indices);
        let (rarm_v, rarm_i) = mod_strikeforce::render::mesh::bake_mc_player_arm(1);
        let right_arm_mesh = upload_simple_mesh("strikeforce_right_arm", &rarm_v, &rarm_i);
        let (larm_v, larm_i) = mod_strikeforce::render::mesh::bake_mc_player_arm(2);
        let left_arm_mesh = upload_simple_mesh("strikeforce_left_arm", &larm_v, &larm_i);

        let (flash_verts, flash_indices) = mod_strikeforce::render::mesh::bake_muzzle_flash();
        let flash_mesh = upload_simple_mesh("strikeforce_flash", &flash_verts, &flash_indices);
        let (fw, fh, flash_rgba) = mod_strikeforce::render::mesh::muzzle_flash_rgba();
        let flash_tex_bg =
            create_rgba_bg(device, queue, &texture_bgl, &sampler, fw, fh, &flash_rgba);

        let (rd_verts, rd_indices) = mod_strikeforce::render::mesh::bake_red_dot_reticle();
        let red_dot_mesh = upload_simple_mesh("strikeforce_red_dot", &rd_verts, &rd_indices);
        let (rdw, rdh, rd_rgba) = mod_strikeforce::render::mesh::red_dot_rgba();
        let red_dot_tex_bg =
            create_rgba_bg(device, queue, &texture_bgl, &sampler, rdw, rdh, &rd_rgba);

        let (ls_verts, ls_indices) = mod_strikeforce::render::mesh::bake_laser_beam();
        let laser_mesh = upload_simple_mesh("strikeforce_laser", &ls_verts, &ls_indices);
        let (lw, lh, l_rgba) = mod_strikeforce::render::mesh::laser_beam_rgba(0xFFFFFF);
        let laser_white_bg = create_rgba_bg(device, queue, &texture_bgl, &sampler, lw, lh, &l_rgba);

        let (mv_verts, mv_indices) = mod_strikeforce::render::mesh::bake_molotov_bottle();
        let molotov_mesh = upload_simple_mesh("strikeforce_molotov", &mv_verts, &mv_indices);
        let (mw, mh, m_rgba) = mod_strikeforce::render::mesh::molotov_texture_rgba();
        let molotov_tex_bg = create_rgba_bg(device, queue, &texture_bgl, &sampler, mw, mh, &m_rgba);

        let (sm_verts, sm_indices) = mod_strikeforce::render::mesh::bake_smoke_speck();
        let smoke_mesh = upload_simple_mesh("strikeforce_smoke", &sm_verts, &sm_indices);
        let (smw, smh, sm_rgba) = mod_strikeforce::render::mesh::smoke_speck_rgba();
        let smoke_tex_bg =
            create_rgba_bg(device, queue, &texture_bgl, &sampler, smw, smh, &sm_rgba);

        let depth_view = create_depth_view(device, size);
        GpuState {
            pipeline,
            translucent_pipeline,
            color_format,
            uniform_bgl,
            texture_bgl,
            sampler,
            fallback_tex_bg,
            arm_glove_tex_bg,
            arm_bare_tex_bg,
            arm_mesh,
            right_arm_mesh,
            left_arm_mesh,
            flash_mesh,
            flash_tex_bg,
            red_dot_mesh,
            red_dot_tex_bg,
            laser_mesh,
            laser_white_bg,
            molotov_mesh,
            molotov_tex_bg,
            smoke_mesh,
            smoke_tex_bg,
            smokes: Vec::with_capacity(32),
            last_flash_seq: 0,
            depth_size: size,
            depth_view,
            meshes: ::std::collections::HashMap::new(),
            textures: ::std::collections::HashMap::new(),
            uniform_slots: Vec::new(),
            last_frame: ::std::time::Instant::now(),
        }
    }

    static GPU: ::std::sync::OnceLock<::std::sync::Mutex<Option<GpuState>>> =
        ::std::sync::OnceLock::new();

    let reg = mod_strikeforce::registry();
    let gpu_cell = GPU.get_or_init(|| ::std::sync::Mutex::new(None));
    let mut gpu_guard = gpu_cell.lock().unwrap_or_else(|e| e.into_inner());
    let needs_init = match gpu_guard.as_ref() {
        None => true,
        Some(g) => g.color_format != hand.color_format,
    };
    if needs_init {
        *gpu_guard = Some(new_gpu(hand.device, hand.queue, hand.color_format, hand.size));
    }
    let gpu = gpu_guard.as_mut().unwrap();

    let now = ::std::time::Instant::now();
    let dt = (now - gpu.last_frame).as_secs_f32().clamp(0.0005, 0.05);
    gpu.last_frame = now;

    let Some(snap) = mod_strikeforce::step_and_snapshot_viewmodel(&reg, dt) else {
        mod_strikeforce::set_viewmodel_laser_view_ray(None);
        // Age out lingering muzzle smoke even when switching away from a gun or zoomed into a scope!
        if !gpu.smokes.is_empty() {
            for s in &mut gpu.smokes {
                s.age += dt;
            }
            gpu.smokes.retain(|s| s.age < s.max_age);
        }
        // Render 3D held CS:GO throwable model when holding any grenade/molotov (with snowball-style throw swing!).
        let Some((gren_kind, light_level, tactical_gloves, throw_t)) =
            mod_strikeforce::snapshot_held_grenade()
        else {
            return;
        };
        let (swing_trans, swing_rot, show_grenade) = if throw_t > 0.001 {
            if throw_t < 0.22 {
                // Brisk wind-up back and up
                let u = throw_t / 0.22;
                let e = u * u * (3.0 - 2.0 * u);
                (
                    glam::Vec3::new(0.05 * e, 0.14 * e, 0.12 * e),
                    glam::Vec3::new(0.45 * e, -0.15 * e, -0.18 * e),
                    true,
                )
            } else if throw_t < 0.56 {
                // Snappy forward-downward snowball throw flick!
                let u = (throw_t - 0.22) / 0.34;
                let e = 1.0 - (1.0 - u) * (1.0 - u);
                let pitch = 0.45 - 1.75 * e;
                (
                    glam::Vec3::new(0.05 - 0.24 * e, 0.14 - 0.42 * e, 0.12 - 0.36 * e),
                    glam::Vec3::new(pitch, -0.15 + 0.55 * e, -0.18 + 0.48 * e),
                    throw_t < 0.34,
                )
            } else {
                // Smoothly raise the next grenade back up into ready stance
                let u = (throw_t - 0.56) / 0.44;
                let e = 1.0 - (1.0 - u) * (1.0 - u);
                (
                    glam::Vec3::new(-0.19 * (1.0 - e), -0.28 * (1.0 - e), -0.24 * (1.0 - e)),
                    glam::Vec3::new(-0.95 * (1.0 - e), 0.30 * (1.0 - e), 0.22 * (1.0 - e)),
                    throw_t > 0.72,
                )
            }
        } else {
            (glam::Vec3::ZERO, glam::Vec3::ZERO, true)
        };
        let swing_mat = Mat4::from_translation(swing_trans)
            * Mat4::from_euler(glam::EulerRot::YXZ, swing_rot.y, swing_rot.x, swing_rot.z);
        if gpu.depth_size != hand.size {
            gpu.depth_size = hand.size;
            gpu.depth_view = create_depth_view(hand.device, hand.size);
        }
        while gpu.uniform_slots.len() < 2 {
            let buf = hand.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("strikeforce_gren_u"),
                size: ::std::mem::size_of::<DrawUniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bg = hand.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("strikeforce_gren_ubg"),
                layout: &gpu.uniform_bgl,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }],
            });
            gpu.uniform_slots.push((buf, bg));
        }
        let aspect = (hand.size[0] as f32) / (hand.size[1].max(1) as f32);
        let proj = Mat4::perspective_rh(60.0_f32.to_radians(), aspect, 0.005, 8.0);
        let arm_mat = swing_mat
            * Mat4::from_translation(glam::Vec3::new(0.36, -0.44, -0.34))
            * Mat4::from_euler(glam::EulerRot::YXZ, -0.22, 1.05, 0.15)
            * Mat4::from_scale(glam::Vec3::splat(0.65));
        let light_info = [light_level, 0.0, 0.0, 0.0];

        if gren_kind == 4 {
            // Genuine 3D Molotov Cocktail glass bottle with amber fuel, cloth rag wick & lit flame!
            let g_mat = swing_mat
                * Mat4::from_translation(glam::Vec3::new(0.28, -0.22, -0.50))
                * Mat4::from_euler(glam::EulerRot::YXZ, -0.42, 0.14, 0.18)
                * Mat4::from_scale(glam::Vec3::splat(0.95));
            let no_tint = [1.0, 1.0, 1.0, 0.0];
            let u0 = DrawUniforms { mvp: (proj * g_mat).to_cols_array_2d(), model: g_mat.to_cols_array_2d(), light_info: [light_level.max(0.75), 0.0, 0.0, 0.0], tint: no_tint };
            let u1 = DrawUniforms { mvp: (proj * arm_mat).to_cols_array_2d(), model: arm_mat.to_cols_array_2d(), light_info, tint: no_tint };
            hand.queue.write_buffer(&gpu.uniform_slots[0].0, 0, mod_strikeforce::render::mesh::bytes_of_slice(&[u0]));
            hand.queue.write_buffer(&gpu.uniform_slots[1].0, 0, mod_strikeforce::render::mesh::bytes_of_slice(&[u1]));

            let mut pass = hand.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("strikeforce_molotov_hand"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: hand.color_view,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &gpu.depth_view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&gpu.pipeline);
            if show_grenade {
                let m_idx = gpu.molotov_mesh.submeshes.first().map(|s| s.index_count).unwrap_or(0);
                pass.set_bind_group(0, &gpu.uniform_slots[0].1, &[]);
                pass.set_bind_group(1, &gpu.molotov_tex_bg, &[]);
                pass.set_vertex_buffer(0, gpu.molotov_mesh.vbuf.slice(..));
                pass.set_index_buffer(gpu.molotov_mesh.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m_idx, 0, 0..1);
            }

            let arm_bg = if tactical_gloves { &gpu.arm_glove_tex_bg } else { &gpu.arm_bare_tex_bg };
            let arm_idx = gpu.arm_mesh.submeshes.first().map(|s| s.index_count).unwrap_or(0);
            pass.set_bind_group(0, &gpu.uniform_slots[1].1, &[]);
            pass.set_bind_group(1, arm_bg, &[]);
            pass.set_vertex_buffer(0, gpu.arm_mesh.vbuf.slice(..));
            pass.set_index_buffer(gpu.arm_mesh.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..arm_idx, 0, 0..1);
            return;
        }

        let Some((pack_idx, g_geo)) = mod_strikeforce::load_grenade_model(gren_kind) else {
            return;
        };
        let gkey = (pack_idx, 0xFFFE, u16::from(gren_kind));
        if !gpu.meshes.contains_key(&gkey) {
            let (verts, indices, submeshes) =
                mod_strikeforce::render::mesh::bake_geometry_multi(&g_geo, None, 1.0 / 16.0);
            let vbuf = hand.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("strikeforce_gren_vb"),
                size: (::std::mem::size_of_val(verts.as_slice())).max(32) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: true,
            });
            if !verts.is_empty() {
                vbuf.slice(..(::std::mem::size_of_val(verts.as_slice()) as u64))
                    .get_mapped_range_mut()
                    .unwrap()
                    .copy_from_slice(mod_strikeforce::render::mesh::bytes_of_slice(&verts));
            }
            vbuf.unmap();
            let ibuf = hand.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("strikeforce_gren_ib"),
                size: (::std::mem::size_of_val(indices.as_slice())).max(16) as u64,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: true,
            });
            if !indices.is_empty() {
                ibuf.slice(..(::std::mem::size_of_val(indices.as_slice()) as u64))
                    .get_mapped_range_mut()
                    .unwrap()
                    .copy_from_slice(mod_strikeforce::render::mesh::bytes_of_slice(&indices));
            }
            ibuf.unmap();
            gpu.meshes.insert(gkey, CachedMesh { vbuf, ibuf, submeshes });
        }
        let mut to_load: Vec<(u16, String)> = Vec::new();
        if let Some(m) = gpu.meshes.get(&gkey) {
            let pack_map = gpu.textures.get(&pack_idx);
            for sub in &m.submeshes {
                if let Some(tk) = &sub.texture_key
                    && !pack_map.is_some_and(|pm| pm.contains_key(tk.as_str()))
                {
                    to_load.push((pack_idx, tk.clone()));
                }
            }
        }
        for (pidx, tref) in to_load {
            let pack_map = gpu.textures.entry(pidx).or_default();
            if !pack_map.contains_key(tref.as_str()) {
                let bg_opt = reg
                    .resolve_texture_entry(pidx, &tref)
                    .and_then(|ep| reg.read_pack_entry(pidx, &ep).ok())
                    .and_then(|png| mod_strikeforce::render::mesh::decode_png_rgba(&png).ok())
                    .map(|(w, h, rgba)| {
                        create_rgba_bg(hand.device, hand.queue, &gpu.texture_bgl, &gpu.sampler, w, h, &rgba)
                    });
                pack_map.insert(tref, bg_opt);
            }
        }
        let g_mat = swing_mat
            * Mat4::from_translation(glam::Vec3::new(0.28, -0.22, -0.52))
            * Mat4::from_euler(glam::EulerRot::YXZ, -0.35, 0.15, 0.12)
            * Mat4::from_scale(glam::Vec3::splat(0.55))
            * Mat4::from_translation(glam::Vec3::new(-0.5, -0.22, -0.5));
        let no_tint = [1.0, 1.0, 1.0, 0.0];
        let u0 = DrawUniforms { mvp: (proj * g_mat).to_cols_array_2d(), model: g_mat.to_cols_array_2d(), light_info, tint: no_tint };
        let u1 = DrawUniforms { mvp: (proj * arm_mat).to_cols_array_2d(), model: arm_mat.to_cols_array_2d(), light_info, tint: no_tint };
        hand.queue.write_buffer(&gpu.uniform_slots[0].0, 0, mod_strikeforce::render::mesh::bytes_of_slice(&[u0]));
        hand.queue.write_buffer(&gpu.uniform_slots[1].0, 0, mod_strikeforce::render::mesh::bytes_of_slice(&[u1]));

        let mut pass = hand.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("strikeforce_held_grenade"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: hand.color_view,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                depth_slice: None,
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &gpu.depth_view,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&gpu.pipeline);
        if show_grenade && let Some(mesh) = gpu.meshes.get(&gkey) {
            pass.set_bind_group(0, &gpu.uniform_slots[0].1, &[]);
            pass.set_vertex_buffer(0, mesh.vbuf.slice(..));
            pass.set_index_buffer(mesh.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            for sub in &mesh.submeshes {
                if sub.index_count == 0 { continue; }
                let tbg = sub
                    .texture_key
                    .as_deref()
                    .and_then(|tk| gpu.textures.get(&pack_idx).and_then(|pm| pm.get(tk)).and_then(Option::as_ref))
                    .unwrap_or(&gpu.fallback_tex_bg);
                pass.set_bind_group(1, tbg, &[]);
                pass.draw_indexed(sub.index_start..(sub.index_start + sub.index_count), 0, 0..1);
            }
        }
        let arm_bg = if tactical_gloves { &gpu.arm_glove_tex_bg } else { &gpu.arm_bare_tex_bg };
        let arm_idx = gpu.arm_mesh.submeshes.first().map(|s| s.index_count).unwrap_or(0);
        pass.set_bind_group(0, &gpu.uniform_slots[1].1, &[]);
        pass.set_bind_group(1, arm_bg, &[]);
        pass.set_vertex_buffer(0, gpu.arm_mesh.vbuf.slice(..));
        pass.set_index_buffer(gpu.arm_mesh.ibuf.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..arm_idx, 0, 0..1);
        return;
    };

    if gpu.depth_size != hand.size {
        gpu.depth_size = hand.size;
        gpu.depth_view = create_depth_view(hand.device, hand.size);
    }

    let aspect = (hand.size[0] as f32) / (hand.size[1].max(1) as f32);
    let base_fov_deg = snap.viewmodel_fov_deg - snap.ads_alpha * 10.0;
    let proj = Mat4::perspective_rh(base_fov_deg.to_radians(), aspect, 0.005, 24.0);

    let hip_only = 1.0 - snap.ads_alpha;
    let base_rot = Mat4::from_euler(
        glam::EulerRot::YXZ,
        (snap.rot_deg.y + snap.fp_rot_deg.y * hip_only).to_radians(),
        (snap.rot_deg.x + snap.fp_rot_deg.x * hip_only).to_radians(),
        (snap.rot_deg.z + snap.fp_rot_deg.z * hip_only).to_radians(),
    );
    let fp_s = glam::Vec3::new(
        snap.fp_scale.x.max(0.01),
        snap.fp_scale.y.max(0.01),
        snap.fp_scale.z.max(0.01),
    );
    let gun_root_unscaled = Mat4::from_translation(glam::Vec3::new(snap.trans.x, snap.trans.y, snap.trans.z))
        * base_rot
        * Mat4::from_scale(glam::Vec3::splat(VIEWMODEL_SCALE));
    let gun_root = gun_root_unscaled * Mat4::from_scale(fp_s);

    let ensure_mesh = |gpu: &mut GpuState,
                       key: (u16, u16, u16),
                       geo: &mod_strikeforce::pack::model::ModelGeometry,
                       only_bone: Option<usize>| {
        if gpu.meshes.contains_key(&key) {
            return;
        }
        let scale = if only_bone.is_some() { 1.0 } else { 1.0 / 16.0 };
        let (verts, indices, submeshes) =
            mod_strikeforce::render::mesh::bake_geometry_multi(geo, only_bone, scale);
        let vbuf = hand.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("strikeforce_vbuf"),
            size: (::std::mem::size_of_val(verts.as_slice())).max(32) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: true,
        });
        if !verts.is_empty() {
            vbuf.slice(..(::std::mem::size_of_val(verts.as_slice()) as u64))
                .get_mapped_range_mut()
                .unwrap()
                .copy_from_slice(mod_strikeforce::render::mesh::bytes_of_slice(&verts));
        }
        vbuf.unmap();
        let ibuf = hand.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("strikeforce_ibuf"),
            size: (::std::mem::size_of_val(indices.as_slice())).max(16) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: true,
        });
        if !indices.is_empty() {
            ibuf.slice(..(::std::mem::size_of_val(indices.as_slice()) as u64))
                .get_mapped_range_mut()
                .unwrap()
                .copy_from_slice(mod_strikeforce::render::mesh::bytes_of_slice(&indices));
        }
        ibuf.unmap();
        gpu.meshes.insert(
            key,
            CachedMesh {
                vbuf,
                ibuf,
                submeshes,
            },
        );
    };

    let mut draws: Vec<((u16, u16, u16), Mat4)> = Vec::with_capacity(10);
    // `(arm_world_mat, arm_kind)`: 0 = centered fallback, 1 = exact MC rightArm, 2 = exact MC leftArm
    let mut arm_draws: Vec<(Mat4, u8)> = Vec::with_capacity(2);
    let center_shift = Mat4::from_translation(glam::Vec3::new(-0.5, -0.5, -0.5));

    match snap.format {
        mod_strikeforce::pack::weapon::PackFormat::TaCClassic => {
            let body_key = (snap.pack_index, snap.gun_id, snap.body_mesh_slot);
            ensure_mesh(gpu, body_key, &snap.model, None);
            // Put `center_shift` BEFORE `body_delta` so glTF rotations pivot cleanly around the gun's Blockbench origin!
            let body_delta = Mat4::from_cols_array_2d(&snap.gltf_body_delta.to_cols_array_2d());
            draws.push((body_key, gun_root * center_shift * body_delta));

            for (part_slot, part_geo, part_delta_raw) in &snap.parts {
                let pkey = (snap.pack_index, snap.gun_id, *part_slot);
                ensure_mesh(gpu, pkey, part_geo, None);
                let pdelta = Mat4::from_cols_array_2d(&part_delta_raw.to_cols_array_2d());
                draws.push((pkey, gun_root * center_shift * pdelta));
            }
            if let Some((optic_slot, optic_geo, optic_xform)) = &snap.mounted_optic {
                let okey = (snap.pack_index, 0xFFFF, *optic_slot);
                ensure_mesh(gpu, okey, optic_geo, None);
                let om = Mat4::from_cols_array_2d(&optic_xform.to_cols_array_2d());
                draws.push((okey, gun_root * center_shift * om));
            }
        }
        mod_strikeforce::pack::weapon::PackFormat::TaCZ => {
            let mut bone_mats = vec![mod_strikeforce::pack::model::Mat4::IDENTITY; snap.model.bones.len()];
            snap.model.evaluate_pose(&snap.bone_transforms, &mut bone_mats);
            let scale_16 = Mat4::from_scale(glam::Vec3::splat(1.0 / 16.0));
            for (b_idx, bone) in snap.model.bones.iter().enumerate() {
                if bone.cube_count == 0 {
                    continue;
                }
                let bkey = (snap.pack_index, snap.gun_id, (b_idx + 1) as u16);
                ensure_mesh(gpu, bkey, &snap.model, Some(b_idx));
                let bm = Mat4::from_cols_array_2d(&bone_mats[b_idx].to_cols_array_2d());
                draws.push((bkey, gun_root * scale_16 * bm));
            }
        }
    }

    // Both animated first-person arms driven by exact vanilla Minecraft `PlayerModel` rightArm/leftArm
    // meshes placed directly in TaC Classic's `RightHand` & `LeftHand` glTF node frames!
    // For guns without glTF hand animations (e.g. DB Short, Remington 870), use unscaled normal-size
    // fallback arms visually aligned to grip the pistol grip and cradle the forend/pump underneath.
    let arm_shift = Mat4::from_translation(glam::Vec3::new(
        snap.arm_offset.x,
        snap.arm_offset.y,
        snap.arm_offset.z,
    ));
    let arm_root_scaled = gun_root_unscaled * arm_shift * Mat4::from_scale(fp_s);
    let arm_root_unscaled = gun_root_unscaled * arm_shift;
    if let Some(rh) = snap.right_hand_mat {
        let m = Mat4::from_cols_array_2d(&rh.to_cols_array_2d());
        arm_draws.push((arm_root_scaled * center_shift * m, 1));
    } else {
        let rh_fallback = Mat4::from_translation(glam::Vec3::new(0.03, -0.18, 1.10))
            * Mat4::from_euler(glam::EulerRot::YXZ, 0.04, -1.46, 0.0);
        arm_draws.push((arm_root_unscaled * rh_fallback, 0));
    }
    if let Some(lh) = snap.left_hand_mat {
        let m = Mat4::from_cols_array_2d(&lh.to_cols_array_2d());
        arm_draws.push((arm_root_scaled * center_shift * m, 2));
    } else {
        let lh_fallback = Mat4::from_translation(glam::Vec3::new(-0.44, -0.40, 0.24))
            * Mat4::from_euler(glam::EulerRot::YXZ, -0.78, -1.16, 0.25);
        arm_draws.push((arm_root_unscaled * lh_fallback, 0));
    }

    // Camera basis for transforming view-space muzzle/ejection-port points into real world space.
    let (r_arr, u_arr, f_arr) =
        mod_strikeforce::math::camera_basis_arrays(snap.cam_yaw_deg, snap.cam_pitch_deg);
    let cam_right = glam::Vec3::from_array(r_arr);
    let cam_up = glam::Vec3::from_array(u_arr);
    let cam_forward = glam::Vec3::from_array(f_arr);
    // `snap.cam_pos` from `host.camera()` is ALREADY at eye level (`world.camera`); do NOT add `cam_eye_height`!
    let cam_eye = glam::DVec3::new(snap.cam_pos[0], snap.cam_pos[1], snap.cam_pos[2]);
    let view_to_world = |v: glam::Vec3| -> glam::DVec3 {
        let w = cam_right * v.x + cam_up * v.y - cam_forward * v.z;
        cam_eye + glam::DVec3::new(w.x as f64, w.y as f64, w.z as f64)
    };
    let world_to_view = |p: glam::DVec3| -> glam::Vec3 {
        let d = (p - cam_eye).as_vec3();
        glam::Vec3::new(d.dot(cam_right), d.dot(cam_up), -d.dot(cam_forward))
    };

    let m = snap.muzzle_offset;
    let muzzle_local = glam::Vec3::new(m.x / 16.0, (m.y - 8.0) / 16.0, (m.z - 8.0) / 16.0);

    // Strictly 1-frame muzzle flash + 1px rising gray muzzle smoke wisps (suppressed when Silencer mounted)!
    let flash_this_frame = snap.muzzle_flash_seq != gpu.last_flash_seq;
    if flash_this_frame {
        gpu.last_flash_seq = snap.muzzle_flash_seq;
        let seed = snap.muzzle_flash_seq.wrapping_mul(2654435761);
        let muzzle_view = gun_root.transform_point3(muzzle_local);
        let muzzle_world = view_to_world(muzzle_view);
        for i in 0..5u32 {
            let s = seed.wrapping_add(i.wrapping_mul(0x9E37_79B9));
            let rx = ((s & 0xFF) as f32 / 255.0) - 0.5;
            let ry = ((s >> 8) & 0xFF) as f32 / 255.0;
            let rz = (((s >> 16) & 0xFF) as f32 / 255.0) - 0.5;
            if gpu.smokes.len() >= 32 {
                gpu.smokes.remove(0);
            }
            gpu.smokes.push(SmokeSpeck {
                world_pos: muzzle_world
                    + glam::DVec3::new((rx * 0.04) as f64, (ry * 0.03) as f64, (rz * 0.04) as f64),
                vel: glam::Vec3::new(rx * 0.22, 0.38 + ry * 0.32, rz * 0.22) + cam_forward * 0.25,
                age: 0.0,
                max_age: 0.42 + ry * 0.24,
            });
        }
    }

    // Step rising 1px muzzle smoke wisps.
    let sim_dt = if snap.playing { dt } else { 0.0 };
    if sim_dt > 0.0 {
        for s in &mut gpu.smokes {
            s.age += sim_dt;
            s.vel.x *= 1.0 - (2.2 * sim_dt).min(0.9);
            s.vel.z *= 1.0 - (2.2 * sim_dt).min(0.9);
            s.world_pos += glam::DVec3::new(
                (s.vel.x * sim_dt) as f64,
                (s.vel.y * sim_dt) as f64,
                (s.vel.z * sim_dt) as f64,
            );
        }
        gpu.smokes.retain(|s| s.age < s.max_age);
    }

    // Strictly 1-frame realistic jagged muzzle flash at the gun's muzzle tip (scaled by Muzzle Brake / hidden by Suppressor)!
    let flash_mat: Option<Mat4> = if flash_this_frame && snap.muzzle_flash_scale > 0.05 {
        Some(
            gun_root
                * Mat4::from_translation(muzzle_local)
                * Mat4::from_rotation_z(snap.muzzle_flash_roll)
                * Mat4::from_scale(glam::Vec3::splat(snap.muzzle_flash_scale)),
        )
    } else {
        None
    };

    // Diegetic 3D holographic red-dot reticle locked dead-center inside the mounted optic's glass window
    // (visible when aiming down sights above `snap.holo_dot_ads` from `settings.json`!).
    let red_dot_mat: Option<Mat4> = if snap.red_dot_active && snap.ads_alpha > snap.holo_dot_ads {
        if let Some(dm_raw) = snap.optic_dot_mat {
            let dm = Mat4::from_cols_array_2d(&dm_raw.to_cols_array_2d());
            Some(gun_root * center_shift * dm)
        } else {
            let so = snap.sight_offset;
            let base_sy = if so.y.abs() > 0.1 {
                ((so.y - 8.0) / 16.0).clamp(-0.25, 0.45)
            } else {
                0.18
            };
            let sy = base_sy + snap.reticle_y_offset;
            let sz = ((so.z - 8.0) / 16.0).clamp(-0.55, 0.15) - 0.12;
            Some(gun_root * Mat4::from_translation(glam::Vec3::new(0.0, sy, sz)))
        }
    } else {
        None
    };

    let smoke_draws: Vec<Mat4> = gpu
        .smokes
        .iter()
        .filter_map(|s| {
            let vpos = world_to_view(s.world_pos);
            if vpos.z > -0.05 || vpos.length_squared() > 100.0 {
                return None;
            }
            let fade = (1.0 - s.age / s.max_age).clamp(0.15, 1.0);
            Some(Mat4::from_translation(vpos) * Mat4::from_scale(glam::Vec3::splat(fade)))
        })
        .collect();

    // Live glowing 3D tactical laser beam locked to the mounted laser diode (moves & rotates with the
    // gun during reload/inspect, supports arbitrary 24-bit RGB config colors, stops on solid walls,
    // and smoothly zeros onto the camera's sightline as you scope in!).
    let laser_mat: Option<(Mat4, [f32; 4])> = if let (Some(rgb), Some(lm_raw)) = (snap.laser_color, snap.laser_mount_mat) {
        let r = ((rgb >> 16) & 0xFF) as f32 / 255.0;
        let g = ((rgb >> 8) & 0xFF) as f32 / 255.0;
        let b = (rgb & 0xFF) as f32 / 255.0;
        let lm = Mat4::from_cols_array_2d(&lm_raw.to_cols_array_2d());
        let diode_mat = gun_root * center_shift * lm;
        let p0 = diode_mat.transform_point3(glam::Vec3::ZERO);
        let fwd_gun = diode_mat.transform_vector3(glam::Vec3::NEG_Z).normalize_or_zero();
        let beam_dir = if snap.laser_free_aim {
            // During reload, inspect, draw, jam clear, or attachment menu, follow the tilting gun barrel freely!
            fwd_gun
        } else {
            // Normal hipfire & ADS: zero the tactical laser onto the center sightline (converging cleanly at target distance)
            // while retaining subtle walk-bob & recoil sway!
            let target_z = snap.laser_length.clamp(2.0, 32.0);
            let aim_target = glam::Vec3::new(0.0, 0.0, -target_z);
            let fwd_aim = (aim_target - p0).normalize_or_zero();
            let converge = (0.90 + 0.10 * snap.ads_alpha).clamp(0.0, 1.0);
            fwd_gun.lerp(fwd_aim, converge).normalize_or_zero()
        };
        let z_axis = -beam_dir;
        let ref_up = if z_axis.y.abs() > 0.96 { glam::Vec3::X } else { glam::Vec3::Y };
        let x_axis = ref_up.cross(z_axis).normalize_or_zero();
        let y_axis = z_axis.cross(x_axis).normalize_or_zero();
        let w_sc = VIEWMODEL_SCALE;
        let z_sc = (snap.laser_length / 14.0).clamp(0.015, 1.0);
        let aligned = Mat4::from_cols(
            (x_axis * w_sc).extend(0.0),
            (y_axis * w_sc).extend(0.0),
            (z_axis * z_sc).extend(0.0),
            p0.extend(1.0),
        );
        // Publish view-space `(p0, beam_dir)` so `render_hand` transforms it with the EXACT current frame's
        // camera pose at full 60–240+ FPS (zero 20 Hz lag and zero 1-frame camera turn lag!).
        mod_strikeforce::set_viewmodel_laser_view_ray(Some((p0.to_array(), beam_dir.to_array())));
        Some((aligned, [r, g, b, 1.0]))
    } else {
        mod_strikeforce::set_viewmodel_laser_view_ray(None);
        None
    };

    let flash_count = usize::from(flash_mat.is_some());
    let red_dot_count = usize::from(red_dot_mat.is_some());
    let laser_count = usize::from(laser_mat.is_some());
    let total_draws =
        draws.len() + arm_draws.len() + smoke_draws.len() + flash_count + red_dot_count + laser_count;
    if total_draws == 0 {
        return;
    }

    // Lazily decode & upload referenced PNG textures (zero per-frame String clones + negative caching!).
    let mut tex_refs_to_load: Vec<(u16, String)> = Vec::new();
    for (mesh_key, _) in &draws {
        if let Some(mesh) = gpu.meshes.get(mesh_key) {
            let pack_map = gpu.textures.get(&mesh_key.0);
            for sub in &mesh.submeshes {
                if let Some(tk) = &sub.texture_key
                    && !pack_map.is_some_and(|pm| pm.contains_key(tk.as_str()))
                {
                    tex_refs_to_load.push((mesh_key.0, tk.clone()));
                }
            }
        }
    }
    for (pack_idx, tex_ref) in tex_refs_to_load {
        let pack_map = gpu.textures.entry(pack_idx).or_default();
        if !pack_map.contains_key(tex_ref.as_str()) {
            let bg_opt = reg
                .resolve_texture_entry(pack_idx, &tex_ref)
                .and_then(|entry_path| reg.read_pack_entry(pack_idx, &entry_path).ok())
                .and_then(|png_bytes| mod_strikeforce::render::mesh::decode_png_rgba(&png_bytes).ok())
                .map(|(w, h, rgba)| {
                    create_rgba_bg(
                        hand.device,
                        hand.queue,
                        &gpu.texture_bgl,
                        &gpu.sampler,
                        w,
                        h,
                        &rgba,
                    )
                });
            pack_map.insert(tex_ref, bg_opt);
        }
    }

    while gpu.uniform_slots.len() < total_draws {
        let buf = hand.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("strikeforce_uniform"),
            size: ::std::mem::size_of::<DrawUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bg = hand.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("strikeforce_uniform_bg"),
            layout: &gpu.uniform_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buf.as_entire_binding(),
            }],
        });
        gpu.uniform_slots.push((buf, bg));
    }

    let light_info = [snap.light_level, 0.0, 0.0, 0.0];
    let unlit_info = [1.0, 1.0, 0.0, 0.0];
    let no_tint = [1.0, 1.0, 1.0, 0.0];
    for (i, (_, model_mat)) in draws.iter().enumerate() {
        let u = DrawUniforms {
            mvp: (proj * *model_mat).to_cols_array_2d(),
            model: model_mat.to_cols_array_2d(),
            light_info,
            tint: no_tint,
        };
        hand.queue.write_buffer(
            &gpu.uniform_slots[i].0,
            0,
            mod_strikeforce::render::mesh::bytes_of_slice(&[u]),
        );
    }
    let arm_base = draws.len();
    for (j, (arm_mat, _)) in arm_draws.iter().enumerate() {
        let slot = arm_base + j;
        let u = DrawUniforms {
            mvp: (proj * *arm_mat).to_cols_array_2d(),
            model: arm_mat.to_cols_array_2d(),
            light_info,
            tint: no_tint,
        };
        hand.queue.write_buffer(
            &gpu.uniform_slots[slot].0,
            0,
            mod_strikeforce::render::mesh::bytes_of_slice(&[u]),
        );
    }
    let smoke_base = arm_base + arm_draws.len();
    for (m_idx, sm_mat) in smoke_draws.iter().enumerate() {
        let slot = smoke_base + m_idx;
        let u = DrawUniforms {
            mvp: (proj * *sm_mat).to_cols_array_2d(),
            model: sm_mat.to_cols_array_2d(),
            light_info,
            tint: no_tint,
        };
        hand.queue.write_buffer(
            &gpu.uniform_slots[slot].0,
            0,
            mod_strikeforce::render::mesh::bytes_of_slice(&[u]),
        );
    }
    let flash_slot = smoke_base + smoke_draws.len();
    if let Some(fmat) = flash_mat {
        let u = DrawUniforms {
            mvp: (proj * fmat).to_cols_array_2d(),
            model: fmat.to_cols_array_2d(),
            light_info: unlit_info,
            tint: no_tint,
        };
        hand.queue.write_buffer(
            &gpu.uniform_slots[flash_slot].0,
            0,
            mod_strikeforce::render::mesh::bytes_of_slice(&[u]),
        );
    }
    let red_dot_slot = flash_slot + flash_count;
    if let Some(rmat) = red_dot_mat {
        let u = DrawUniforms {
            mvp: (proj * rmat).to_cols_array_2d(),
            model: rmat.to_cols_array_2d(),
            light_info: unlit_info,
            tint: no_tint,
        };
        hand.queue.write_buffer(
            &gpu.uniform_slots[red_dot_slot].0,
            0,
            mod_strikeforce::render::mesh::bytes_of_slice(&[u]),
        );
    }

    let laser_slot = red_dot_slot + red_dot_count;
    if let Some((lmat, ltint)) = laser_mat {
        let u = DrawUniforms {
            mvp: (proj * lmat).to_cols_array_2d(),
            model: lmat.to_cols_array_2d(),
            light_info: unlit_info,
            tint: ltint,
        };
        hand.queue.write_buffer(
            &gpu.uniform_slots[laser_slot].0,
            0,
            mod_strikeforce::render::mesh::bytes_of_slice(&[u]),
        );
    }

    let mut pass = hand.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("strikeforce_viewmodel"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: hand.color_view,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &gpu.depth_view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });

    pass.set_pipeline(&gpu.pipeline);
    for (i, (mesh_key, _)) in draws.iter().enumerate() {
        let Some(mesh) = gpu.meshes.get(mesh_key) else {
            continue;
        };
        if mesh.submeshes.is_empty() {
            continue;
        }
        pass.set_bind_group(0, &gpu.uniform_slots[i].1, &[]);
        pass.set_vertex_buffer(0, mesh.vbuf.slice(..));
        pass.set_index_buffer(mesh.ibuf.slice(..), wgpu::IndexFormat::Uint32);
        for sub in &mesh.submeshes {
            if sub.index_count == 0 {
                continue;
            }
            let tex_bg = sub
                .texture_key
                .as_deref()
                .and_then(|tk| gpu.textures.get(&mesh_key.0).and_then(|pm| pm.get(tk)).and_then(Option::as_ref))
                .unwrap_or(&gpu.fallback_tex_bg);
            pass.set_bind_group(1, tex_bg, &[]);
            pass.draw_indexed(sub.index_start..(sub.index_start + sub.index_count), 0, 0..1);
        }
    }
    let arm_bg = if snap.tactical_gloves {
        &gpu.arm_glove_tex_bg
    } else {
        &gpu.arm_bare_tex_bg
    };
    for (j, (_, arm_kind)) in arm_draws.iter().enumerate() {
        let slot = arm_base + j;
        let mesh = match arm_kind {
            1 => &gpu.right_arm_mesh,
            2 => &gpu.left_arm_mesh,
            _ => &gpu.arm_mesh,
        };
        let arm_idx_count = mesh.submeshes.first().map(|s| s.index_count).unwrap_or(0);
        pass.set_bind_group(0, &gpu.uniform_slots[slot].1, &[]);
        pass.set_bind_group(1, arm_bg, &[]);
        pass.set_vertex_buffer(0, mesh.vbuf.slice(..));
        pass.set_index_buffer(mesh.ibuf.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..arm_idx_count, 0, 0..1);
    }
    // Switch to depth-read / depth-write-OFF translucent pipeline for smoke, flash, holo reticle, and laser!
    pass.set_pipeline(&gpu.translucent_pipeline);
    let sm_idx_count = gpu
        .smoke_mesh
        .submeshes
        .first()
        .map(|s| s.index_count)
        .unwrap_or(0);
    for m_idx in 0..smoke_draws.len() {
        let slot = smoke_base + m_idx;
        pass.set_bind_group(0, &gpu.uniform_slots[slot].1, &[]);
        pass.set_bind_group(1, &gpu.smoke_tex_bg, &[]);
        pass.set_vertex_buffer(0, gpu.smoke_mesh.vbuf.slice(..));
        pass.set_index_buffer(gpu.smoke_mesh.ibuf.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..sm_idx_count, 0, 0..1);
    }
    if flash_mat.is_some() {
        let fl_idx_count = gpu
            .flash_mesh
            .submeshes
            .first()
            .map(|s| s.index_count)
            .unwrap_or(0);
        pass.set_bind_group(0, &gpu.uniform_slots[flash_slot].1, &[]);
        pass.set_bind_group(1, &gpu.flash_tex_bg, &[]);
        pass.set_vertex_buffer(0, gpu.flash_mesh.vbuf.slice(..));
        pass.set_index_buffer(gpu.flash_mesh.ibuf.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..fl_idx_count, 0, 0..1);
    }
    if red_dot_mat.is_some() {
        let rd_idx_count = gpu
            .red_dot_mesh
            .submeshes
            .first()
            .map(|s| s.index_count)
            .unwrap_or(0);
        pass.set_bind_group(0, &gpu.uniform_slots[red_dot_slot].1, &[]);
        pass.set_bind_group(1, &gpu.red_dot_tex_bg, &[]);
        pass.set_vertex_buffer(0, gpu.red_dot_mesh.vbuf.slice(..));
        pass.set_index_buffer(gpu.red_dot_mesh.ibuf.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..rd_idx_count, 0, 0..1);
    }
    if laser_mat.is_some() {
        let ls_idx_count = gpu
            .laser_mesh
            .submeshes
            .first()
            .map(|s| s.index_count)
            .unwrap_or(0);
        pass.set_bind_group(0, &gpu.uniform_slots[laser_slot].1, &[]);
        pass.set_bind_group(1, &gpu.laser_white_bg, &[]);
        pass.set_vertex_buffer(0, gpu.laser_mesh.vbuf.slice(..));
        pass.set_index_buffer(gpu.laser_mesh.ibuf.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..ls_idx_count, 0, 0..1);
    }
}
