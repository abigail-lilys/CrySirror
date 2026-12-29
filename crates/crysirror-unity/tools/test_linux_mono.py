#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Exercise Linux Mono player modules with API, media and rendering harnesses."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile


def cases(version):
    major, minor, _ = version.split(".", 2)
    yield "audio::clip_provider::original_lts_clip_provider_offsets"
    yield "dsp::managed_2019_dsp_graph_clock_and_buffer"
    yield "video::legacy::original_linux_pull_video_textures_audio_and_lifetime"
    # 6000.3 moved Handle to AudioModule and changed its allocation flags.
    if major != "6000" or int(minor) < 3:
        yield "dsp::standalone::tests::original_dsp_block_generations_and_mix"
        yield "dsp::standalone::tests::original_dsp_pcm_transaction"
    if major in ("2020", "2021", "2022"):
        yield "animation::stream::motion_tests::original_lts_animation_motion"
        yield "physics::body::articulation::lts_tests::original_lts_articulation"
    if major in ("2021", "2022"):
        yield "runtime_services::file_io::original_baselib_sync_files"


def rendering_cases(version, managed, temp, env, netstandard):
    if version.startswith(("2020.", "2021.")):
        return ["batch_renderer_group::legacy::tests::original_legacy_brg_flags_and_metadata"]
    if not (managed / "mscorlib.dll").is_file():
        raise SystemExit("The GUI callback harness needs a player base library in Managed.")
    modules = ("Core", "SharedInternals", "ManagedKernel", "Scripting", "UICommon",
               "IMGUI", "TextRendering")
    refs = [f"-r:{netstandard.resolve(strict=True)}"] if netstandard else []
    for module in modules:
        path = managed / f"UnityEngine.{module}Module.dll"
        if path.is_file():
            refs.append(f"-r:{path}")

    def compile_probe(name, key, flags):
        dest = temp / f"{name}.dll"
        source = Path(__file__).resolve().parents[1] / "tests" / "fixtures" / f"{name}.cs"
        subprocess.run(["mcs", "-target:library", *refs, *flags, f"-out:{dest}", source],
                       check=True)
        env[key] = str(dest)

    flags = ["-unsafe"]
    tests = ["batch_renderer_group::direct::original_direct_culling",
             "imgui::event::queue::original_imgui_event_queue",
             "imgui::support::original_imgui_window_layout_and_callback"]
    if version.startswith(("2022.", "2023.")):
        flags.append("-define:BRG_LEGACY_CALLBACK")
    if version.startswith("2022."):
        flags.append("-define:BRG_INSTANCE_ID")
        tests.extend(["batch_renderer_group::registration::original_brg_registration",
                      "ui::canvas_renderer_native::tests::original_direct_canvas_mesh"])
    compile_probe("BatchRendererLifecycle", "UNITY_BRG_HARNESS", flags)
    compile_probe("GuiWindow", "GUI_WINDOW_HARNESS", [])
    return tests


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="crysirror-unity --lib test executable")
    parser.add_argument("version", choices=[
        "2020.3.49f1", "2021.3.45f2", "2022.3.62f3", "2023.1.22f1", "2023.2.22f1",
        "6000.0.85f2", "6000.1.17f1", "6000.2.15f1", "6000.3.30f1",
        "6000.4.12f1", "6000.5.11f1", "6000.6.12f1", "6000.7.0f1",
    ])
    parser.add_argument("managed", type=Path, help="matching Linux player Managed directory")
    suite = parser.add_mutually_exclusive_group()
    suite.add_argument("--api-state", action="store_true",
                       help="run graphics, web, VFX, hierarchy, accessibility and content checks (set UNITY_TEST_FONT to include system fonts)")
    suite.add_argument("--core-only", action="store_true",
                       help="exercise buffer counters, Baselib, v2 threaded batches, instance IDs, empty textures and skinned vertex buffers")
    suite.add_argument("--render-only", action="store_true",
                       help="exercise batch rendering and GUI instead of the A/V suite")
    suite.add_argument("--managed-mesh", action="store_true",
                       help="check managed GraphicsBuffer returns in 2022.3 and 2023.1")
    suite.add_argument("--compute-data", type=Path,
                       help="run the nineteen DXBC kernels with an installed 2020.3.33f1 HDRP data directory")
    parser.add_argument("--netstandard", type=Path, help="Mono netstandard facade for mcs")
    args = parser.parse_args()
    managed = str(args.managed.resolve(strict=True))
    version = args.version
    if args.managed_mesh and version not in ("2022.3.62f3", "2023.1.22f1"):
        parser.error("--managed-mesh requires 2022.3.62f3 or 2023.1.22f1")
    if version == "2023.1.22f1" and not (args.managed_mesh or args.core_only or args.compute_data or args.api_state):
        parser.error("the 2023.1.22f1 CoreModule requires --managed-mesh, --core-only or --compute-data")
    with tempfile.TemporaryDirectory() as tmp:
        media = Path(tmp) / "frames.webm"
        if not (args.render_only or args.managed_mesh or args.compute_data or args.core_only or args.api_state):
            subprocess.run([
                "ffmpeg", "-v", "error", "-nostdin", "-f", "lavfi", "-i",
                "testsrc2=size=64x64:duration=1:rate=5", "-f", "lavfi", "-i",
                "aevalsrc=0.25*sgn(sin(2*PI*331*t))|0:s=48000:d=1",
                "-metadata:s:a:0", "language=jpn", "-c:v", "libvpx", "-threads", "1",
                "-c:a", "vorbis", "-strict", "experimental", "-f", "webm", "-n", media,
            ], check=True)
        env = dict(os.environ, UNITY_FRAMEWORK_DIR=managed, UNITY_FRAMEWORK_VERSION=version,
                   UNITY_MODULES_2019=managed, UNITY_TEST_VERSION=version,
                   UNITY_SUPPORT_DIR=managed, UNITY_VP8_PROBE=str(media), TMPDIR=tmp)
        if args.api_state:
            selected = ["playerloop::original_player_loop_phases_round_trip",
                        "compute::modern::original_buffer_counter_flags",
                        "ray_tracing::parameters::tests::original_ray_shader_state"]
            if version.startswith(("2022.3.", "2023.", "6000.")):
                selected.append("sorting::tests::original_group_sort_and_batch_filter")
            if version.startswith(("2023.2.", "6000.")):
                selected.append("imgui::font::text_rect::tests::original_style_text_rect")
                selected.append("physics::body::articulation::lts_tests::original_player_articulation")
                selected.append("physics::holder::original_collider_geometry")
                selected.append("physics::immediate::original_immediate_contacts")
            if version.startswith(("2020.3.", "2021.3.", "2022.3.")):
                selected.append("physics::body::articulation::lts_tests::original_lts_articulation")
            if version.startswith("6000."):
                selected.append("virtual_texturing::tests::original_disabled_virtual_textures")
            if version.startswith("6000.7."):
                selected.append("audio::control_context::tests::original_audio_clip_processor")
                selected.append("audio::control_context::tests::original_audio_processor_seek")
                selected.append("audio::control_context::tests::original_audio_processor_data")
            if version != "2023.1.22f1":
                selected.append("virtual_texturing::tests::original_virtual_texture_player")
                selected.append("runtime::input6::original_preconfigured_controller_names")
                if not version.startswith("2020."):
                    selected.append("runtime::input6::touch::original_player_simulate_touch_scope")
            if version.startswith(("2023.", "6000.")) and not version.startswith(("6000.5.", "6000.6.", "6000.7.")):
                selected.append("sprite_data::skinning::tests::original_sprite_bone_transforms")
            if version.startswith(("2023.2.", "6000.")):
                selected.append("audio::random_container::tests::original_container_observers")
                selected.append("audio::random_container::tests::original_container_level_follows_pcm_and_transport")
                selected.append("sprite_data::skinning::tests::original_sprite_spline_mesh_count")
                selected.append("audio::output::playables::tests::original_audio_playable_pcm_position")
                selected.append("audio::output::playables::tests::original_audio_playable_mixer")
            if version != "2023.1.22f1":  # The 2023.1 capture is CoreModule-only.
                selected.append("web::curl::tests::original_curl_transaction")
                selected.append("animation::stream::motion_tests::original_lts_animation_motion")
            if version.startswith("2023.2."):
                selected.append("physics2d::queries::release2023::cast_tests::original_short_list_casts")
            if version.startswith(("2021.3.", "2022.3.", "2023.2.", "6000.")):
                selected.append("terrain::scatter::transforms::original_terrain_transform_patches")
                selected.append("vfx::spawner::population::tests::original_vfx_standalone_calls")
            if version.startswith(("2022.3.", "2023.2.", "6000.")):
                selected.extend([
                    "sprite_masks::original_sprite_mask_presence",
                    "terrain::scatter::original_terrain_detail_scatter",
                ])
            if version.startswith(("2023.2.", "6000.")) and not version.startswith(("6000.6.", "6000.7.")):
                selected.append("animation::clips::injected_events::original_animation_event_buffers")
            if version.startswith(("2023.", "6000.")):
                selected.append("sprite_data::clipper::tests::original_u2d_clipper_geometry")
                selected.append("release2023::graphics_texture::original_graphics_texture_lifetime")
                selected.append("ray_tracing::unavailable::original_ray_unavailable")
            if version.startswith("6000."):
                selected.append("graphics_state_collection::variants::original_graphics_state_variants")
                if version.startswith(("6000.5.", "6000.6.", "6000.7.")):
                    selected.append("binding_spans::core_string::original_core_string_allocator")
                    selected.append("web::streams::original_stream_transport")
                if not version.startswith(("6000.0.", "6000.1.")):
                    selected.append("animation::stream::entities::original_animation_entity_channels")
                if env.get("UNITY_TEST_FONT"):
                    selected.append("font_engine::system::tests::original_font_system_catalogue")
            if version.startswith(("2022.3.", "2023.2.", "6000.")):
                selected.extend([
                    "vfx::spawner::batches::tests::original_batch_lifecycle",
                    "vfx::spawner::population::tests::original_vfx_population_padding_and_recreation",
                    "runtime_services::content::tests::original_content_file_ownership",
                    "runtime_services::content::tests::original_content_scene_integration",
                    "runtime_services::content::tests::original_content_dependency_failure",
                ])
            if version.startswith(("6000.3.", "6000.4.", "6000.5.", "6000.6.", "6000.7.")):
                selected.append("graphics_state_collection::states::original_graphics_state_builders")
                selected.append("audio::control_context::tests::original_audio_control_context")
                selected.append("physics2d::low_level::dynamics::definition::drawing::original_physics_world_draw_state")
                selected.append("physics2d::geometry::tests::original_geometry_api")
                selected.append("physics2d::low_level::dynamics::composer::tests::original_physics_composer")
            if version.startswith(("6000.5.", "6000.6.", "6000.7.")):
                selected.append("uir::panel_renderer::original_panel_renderer")
            if env.get("UNITY_HIERARCHY_CALLBACK_PROBE") and version.startswith(("6000.6.", "6000.7.")):
                selected.append("hierarchy::handlers::tests::original_hierarchy_callbacks")
                selected.append("physics2d::low_level::dynamics::tests::original_physics_user_data_object")
                selected.append("web::streams::original_request_protocol")
            if version.startswith(("2023.2.", "6000.")):
                if env.get("UNITY_ANIMATION_INFO_PROBE") and version.startswith(("6000.5.", "6000.6.", "6000.7.")):
                    selected.append("animation::legacy::events::info::original_animation_event_info")
                if env.get("UNITY_DATA_PLAYABLE_PROBE"):
                    selected.append("playables::outputs::data::systems::original_data_playable_systems")
                if env.get("UNITY_HIERARCHY_PROBE"):
                    selected.append("hierarchy::handlers::tests::original_hierarchy_handler_registration")
                selected.extend([
                    "string_marshalling::tests::original_string_marshalling",
                    "runtime_services::sockets::tests::original_baselib_socket_io",
                    "hierarchy::types::original_hierarchy_node_types",
                    "physics2d::queries::composited::original_composite_membership",
                    "hierarchy::handlers::tests::original_hierarchy_helper_identity",
                    "runtime_services::content::tests::original_content_archive_vfs",
                    "runtime_services::content::tests::original_archive_namespace_isolation",
                    "hierarchy::original_hierarchy_tree",
                    "hierarchy::commands::original_hierarchy_command_stream",
                    "hierarchy::flattened::model::query::tests::original_hierarchy_query_projection",
                    "accessibility_nodes::original_accessibility_hierarchy",
                    "accessibility_nodes::original_accessibility_nodes",
                ])
        elif args.core_only:
            selected = ["runtime_services::sockets::tests::original_baselib_socket_io",
                        "compute::modern::original_buffer_counter_flags"]
            # AllocatePagesEx first appears in the 2023.2 sample.
            if version.startswith(("2023.2.", "6000.")):
                selected.append("runtime_services::pages_2019::original_baselib_pages_and_access_changes")
            if not version.startswith(("2020.", "2021.")):
                selected.append("batch_renderer_group::direct::threaded_metadata_and_group_lifetime")
        elif args.managed_mesh:
            selected = ["mesh::buffers::managed_views::original_managed_mesh_views"]
        elif args.compute_data:
            qa = Path(tmp) / "qa"
            qa.mkdir()
            env.update(UNITY_DATA=str(args.compute_data.resolve(strict=True)), UNITY_QA_STATE=str(qa))
            selected = ["compute::kernel::tests::original_compute_buffer_dispatch",
                        "compute::textures::tests::original_hdrp_texture_dispatch",
                        "compute::textures::tests::original_hdrp_mip_groups",
                        "compute::textures::tests::original_hdrp_sampled_clouds"]
        elif args.render_only:
            selected = rendering_cases(version, Path(managed), Path(tmp), env, args.netstandard)
        else:
            selected = cases(version)
        names = ["native::bind::" + case for case in selected]
        if args.core_only and version.startswith(("2023.", "6000.")):
            names.append("native::bind::core::instance_pointer::original_instance_pointer_and_script_flag")
            names.append("native::bind::material::empty_texture::"
                         "original_empty_texture_constructor_and_image_upload")
            names.append("native::render::static_world::skinned_root_bone_tests::"
                         "original_skinned_renderer_root_bone_chooses_actual_draw_palette_space")
        run = subprocess.run([
            args.binary.resolve(), "--exact", "--ignored", "--test-threads=1", *names,
        ], env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        print(version, run.stdout, flush=True)
        if run.returncode or f"test result: ok. {len(names)} passed;" not in run.stdout:
            raise SystemExit(f"{version} failed or did not execute the full set of probes")


if __name__ == "__main__":
    main()
