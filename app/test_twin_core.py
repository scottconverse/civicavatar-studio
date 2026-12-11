import json
import math
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent))

import twin_core as tc  # noqa: E402

# ---------------------------------------------------------------- segment math


def test_segment_fits_in_footage_is_one_forward_piece():
    plan = tc.build_segment_plan(30.0, 179.84, 12.3)
    assert len(plan) == 1
    assert plan[0]["reverse"] is False
    assert plan[0]["src_start"] == 30.0
    assert plan[0]["src_end"] == pytest.approx(30.0 + tc.plan_duration(plan))
    assert tc.plan_duration(plan) >= 12.3
    assert tc.plan_duration(plan) - 12.3 < 1 / tc.FPS + 1e-9


def test_segment_ping_pongs_when_audio_is_longer():
    plan = tc.build_segment_plan(0.0, 100.0, 250.0)
    assert [p["reverse"] for p in plan] == [False, True, False]
    assert [p["duration"] for p in plan] == [100.0, 100.0, 50.0]
    assert tc.plan_duration(plan) == pytest.approx(250.0)
    for piece in plan:
        assert piece["src_start"] == 0.0
        assert 0.0 < piece["src_end"] <= 100.0


def test_segment_exactly_two_passes_does_not_add_a_third():
    plan = tc.build_segment_plan(10.0, 60.0, 100.0)
    assert len(plan) == 2
    assert plan[0]["reverse"] is False and plan[1]["reverse"] is True


def test_segment_rounds_up_to_whole_frames():
    plan = tc.build_segment_plan(0.0, 10.0, 1.001)
    assert tc.plan_duration(plan) == pytest.approx(1.04)  # 26 frames at 25 fps


def test_segment_second_pass_respects_start_offset():
    plan = tc.build_segment_plan(30.0, 40.0, 15.0)
    assert plan[0]["src_start"] == 30.0 and plan[0]["src_end"] == pytest.approx(40.0)
    assert plan[1]["duration"] == pytest.approx(5.0)
    assert plan[1]["reverse"] is True


def test_segment_rejects_bad_input():
    with pytest.raises(ValueError):
        tc.build_segment_plan(0.0, 10.0, 0.0)
    with pytest.raises(ValueError):
        tc.build_segment_plan(10.0, 10.0, 5.0)


def test_plan_duration_matches_frame_quantized_total():
    plan = tc.build_segment_plan(0.0, 7.0, 3.333)
    assert math.isclose(tc.plan_duration(plan), math.ceil(3.333 * 25) / 25)


# ------------------------------------------------------------------- captions

WORDS = [
    {"word": "Good", "start": 0.0, "end": 0.3},
    {"word": "evening,", "start": 0.3, "end": 0.8},
    {"word": "neighbors.", "start": 0.8, "end": 1.4},
    {"word": "The", "start": 1.5, "end": 1.6},
    {"word": "town", "start": 1.6, "end": 1.9},
    {"word": "council", "start": 1.9, "end": 2.3},
    {"word": "meets", "start": 2.3, "end": 2.6},
    {"word": "Tuesday", "start": 2.6, "end": 3.0},
    {"word": "at", "start": 3.0, "end": 3.1},
    {"word": "seven.", "start": 3.1, "end": 3.5},
]


def test_caption_lines_break_on_sentence_and_max_words():
    lines = tc.split_caption_lines(WORDS, max_words=7)
    assert [" ".join(w["word"] for w in line) for line in lines] == [
        "Good evening, neighbors.",
        "The town council meets Tuesday at seven.",
    ]
    assert all(len(line) <= 7 for line in lines)


def test_caption_lines_force_break_at_max_words_without_punctuation():
    words = [{"word": f"w{i}", "start": i, "end": i + 0.5} for i in range(10)]
    lines = tc.split_caption_lines(words, max_words=4)
    assert [len(line) for line in lines] == [4, 4, 2]


def test_words_to_cues_spans_first_to_last_word():
    cues = tc.words_to_cues(WORDS)
    assert cues[0]["start"] == 0.0 and cues[0]["end"] == 1.4
    assert cues[1]["start"] == 1.5 and cues[1]["end"] == 3.5


def test_format_timestamp_srt_and_vtt():
    assert tc.format_timestamp(0) == "00:00:00,000"
    assert tc.format_timestamp(3661.234) == "01:01:01,234"
    assert tc.format_timestamp(62.5, ".") == "00:01:02.500"
    assert tc.format_timestamp(-1) == "00:00:00,000"


def test_format_srt_numbers_cues_and_uses_comma():
    srt = tc.format_srt(tc.words_to_cues(WORDS))
    assert srt.startswith("1\n00:00:00,000 --> 00:00:01,400\nGood evening, neighbors.\n")
    assert "\n2\n00:00:01,500 --> 00:00:03,500\n" in srt
    assert srt.endswith("\n")


def test_format_vtt_has_header_and_dot_milliseconds():
    vtt = tc.format_vtt(tc.words_to_cues(WORDS))
    assert vtt.startswith("WEBVTT\n")
    assert "00:00:00.000 --> 00:00:01.400" in vtt
    assert "," not in vtt.split("WEBVTT")[1].split("\n")[2]


def test_restore_punctuation_copies_script_marks_onto_aligned_words():
    aligned = [{"word": "Good", "start": 0, "end": 0.3},
               {"word": "evening", "start": 0.3, "end": 0.8},
               {"word": "neighbors", "start": 0.8, "end": 1.4}]
    restored = tc.restore_punctuation(aligned, "Good evening, neighbors.")
    assert [w["word"] for w in restored] == ["Good", "evening,", "neighbors."]


def test_caption_cues_break_on_restored_punctuation():
    aligned = [{"word": w, "start": i, "end": i + 0.5}
               for i, w in enumerate(["Good", "evening", "neighbors", "The", "town"])]
    cues = tc.words_to_cues(tc.restore_punctuation(aligned, "Good evening, neighbors. The town"))
    assert len(cues) == 2
    assert cues[0]["end"] == 2.5


# ----------------------------------------------------------------------- ASS


def test_ass_escape_handles_braces_backslash_and_newlines():
    assert tc.ass_escape("a{b}c") == r"a\{b\}c"
    assert tc.ass_escape("a\\b") == "a\\\\b"
    assert tc.ass_escape("line1\nline2") == r"line1\Nline2"


def test_ass_time_uses_centiseconds():
    assert tc.ass_time(0) == "0:00:00.00"
    assert tc.ass_time(61.239) == "0:01:01.24"
    assert tc.ass_time(3661.5) == "1:01:01.50"


def test_build_ass_has_base_line_and_word_highlights():
    ass = tc.build_ass(tc.words_to_cues(WORDS))
    assert "[V4+ Styles]" in ass and "Style: Caption" in ass
    dialogues = [line for line in ass.splitlines() if line.startswith("Dialogue:")]
    assert len(dialogues) == 2 + len(WORDS)
    first_highlight = next(d for d in dialogues if d.startswith("Dialogue: 1,"))
    assert tc.HIGHLIGHT_COLOR in first_highlight and tc.RESET_COLOR in first_highlight
    assert first_highlight.split(",,")[-1].startswith(tc.HIGHLIGHT_COLOR + "Good")


# --------------------------------------------------------------------- files


def test_captions_for_transcript_returns_all_three_formats():
    out = tc.captions_for_transcript(WORDS, "Good evening, neighbors. The town council meets Tuesday at seven.")
    assert out["srt"].startswith("1\n")
    assert out["vtt"].startswith("WEBVTT\n")
    assert "[Events]" in out["ass"]
    assert out["cues"] == 2 and out["words"] == len(WORDS)


def test_write_captions_writes_files_with_utf8(tmp_path):
    words_json = tmp_path / "words.json"
    words_json.write_text(json.dumps({"words": WORDS}, ensure_ascii=False), encoding="utf-8")
    srt, vtt, ass = tmp_path / "a.srt", tmp_path / "a.vtt", tmp_path / "a.ass"
    result = tc.write_captions(words_json, "Good evening, neighbors.", srt, vtt, ass)
    assert result["cues"] == 2
    assert srt.read_text(encoding="utf-8").startswith("1\n")
    assert vtt.read_text(encoding="utf-8").startswith("WEBVTT")
    assert "Dialogue: 0" in ass.read_text(encoding="utf-8")


# ----------------------------------------------------------------- misc math


def test_ffmpeg_filter_path_escapes_windows_drive_and_backslashes():
    path = r"Z:\media\out\en.ass"
    assert tc.ffmpeg_filter_path(path) == r"Z\:/media/out/en.ass"


def test_word_match_percent_ignores_case_and_punctuation():
    assert tc.word_match_percent("Hello, world.", "hello world") == 100.0
    assert tc.word_match_percent("one two three", "one two") < 100.0


def test_split_sentences_mirrors_tts_chunking():
    assert tc.split_sentences("One. Two! Three?") == ["One. Two! Three?"]
    chunks = tc.split_sentences("This is a sentence. " * 20)
    assert len(chunks) > 1
    assert all(len(c) <= 240 for c in chunks)
    assert tc.split_sentences("   ") == []
