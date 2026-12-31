"""Cross-crate acceptance table. Every row must have a passing executable check."""
from pathlib import Path
import re
import sys

# Run with the app, media and real-decode cargo logs from one build. The
# fixture harness must set LUGE_MEDIA_FIXTURES and check the emitted files.
if len(sys.argv) != 4:
    sys.exit("usage: playback_ladder.py app.log media.log decode.log")
logs = [Path(arg) for arg in sys.argv[1:]]
results = {}
for path in logs:
    log = path.read_text()
    if 'test result: ok.' not in log or 'test result: FAILED' in log:
        sys.exit(f"Suite did not pass: {path}")

    # Injected packet damage produces FFmpeg diagnostics between the
    # test name and its result. Only strip complete codec diagnostic lines.
    if path == logs[2]:
        if "test result: ok. 1 passed; 0 failed; 0 ignored;" not in log:
            sys.exit("Run the real-media test separately with LUGE_MEDIA_FIXTURES")
        log = re.sub(r"\[[^\]\n]+ @ 0x[0-9a-f]+\] [^\n]*\n", "", log)
    results[path] = log

rows=[
# scenario, step, picture, audio, notice, exact test
("P7 MEL",2,"DV 8.1","original","silent","mel_starts_as_8_1_without_a_retry_even_if_the_parser_failed"),
("FLAC ALAC PCM mono/stereo",2,"original","PCM","silent","every_loss_is_named_and_a_change_that_loses_nothing_is_silent"),
("equal copy",1,"equal","original","silent","both_modes_choose_the_best_intact_copy_and_honour_a_pin"),
("FEL unavailable",3,"DV 8.1","original","full layer lost","every_loss_is_named_and_a_change_that_loses_nothing_is_silent"),
("DV 7/8.1 without DV",3,"HDR10","original","Dolby Vision lost","a_lesser_picture_is_named_unless_the_viewer_chose_it"),
("lesser copy",3,"lower resolution","original","resolution","a_lesser_picture_is_named_unless_the_viewer_chose_it"),
("DTS-HD / DTS:X core",3,"original","DTS","extension lost","rc2_enabler_legacy_optical_is_independent_of_an_hdmi_driver"),
("TrueHD or DTS no route",3,"original","alternate or PCM stereo","track or surround loss","every_loss_is_named_and_a_change_that_loses_nothing_is_silent"),
("stereo over 48 kHz",3,"original","resampled PCM","rate loss","every_loss_is_named_and_a_change_that_loses_nothing_is_silent"),
("J1 FLAC ALAC PCM 5.1/7.1",3,"DV 7","AC3 5.1 or PCM stereo","codec and layout","local_surround_preserves_original_dolby_vision_and_respects_output"),
("J2 HEVC TS/M2TS",2,"HEVC HLG","original","silent","transport_and_surround_real_media"),
("J3 HLG",1,"HLG","original","silent","hlg_and_hdr10_plus_have_separate_capability_and_notice_rules"),
("J3 Profile 5 without DV",4,"tone mapped SDR","AAC","conversion","fallback_is_bound_to_the_actual_panel_mix_limits_and_segment_reader"),
("J4 other containers",2,"HLS HEVC copy","AC3 copy","silent","server_ladder_matrix"),
("J5 HDR10+",3,"HDR10","original","scene adjustments","hlg_and_hdr10_plus_have_separate_capability_and_notice_rules"),
("4K DV audio-only",3,"original DV","AC3 5.1","codec change","the_only_multichannel_main_mix_keeps_the_4k_dolby_vision_file"),
("picture failure with TrueHD",4,"H264 SDR","AAC 5.1","picture and lossless sound","server_ladder_matrix"),
("both fail",4,"H264 SDR","AAC stereo","picture and sound","server_ladder_matrix"),
("no route",0,"none","none","cannot play","server_ladder_matrix"),
("same resolution lower rate",3,"lower bitrate","original","bitrate loss","automatic_lower_rate_is_named_only_with_evidence_and_no_viewer_pin"),
("surround switch and speed",3,"original","AC3 at 1x","object loss","surround_load_is_selected_per_mix_and_only_at_normal_speed"),
("fixed HLS audio",3,"HEVC HDR","AAC 5.1 to AC3","codec change","fixed_hls_keeps_dolby_copy_and_only_encodes_six_channel_aac"),
("retry spent",0,"none","none","cannot play","no_conversion_can_follow_a_consumed_local_recovery"),
]
for scenario,step,picture,sound,notice,test in rows:
    candidates = logs[2:] if test == "transport_and_surround_real_media" else logs[:2]
    evidence = [p.name for p in candidates if re.search(r'::'+test+r' \.\.\. ok$',results[p],re.M)]
    assert evidence,(scenario,test)
    print(scenario,step,picture,sound,notice,evidence,sep=' | ')
print(len(rows),'rows passed')
