"""Pure tests for voice_pick: splitting and scoring on synthetic audio."""

from __future__ import annotations

import math

import numpy as np

from voice_pick import (
    audio_metrics,
    build_clips,
    expressiveness,
    find_disfluencies,
    pick_roles,
    score_signals,
    sentence_units,
    word_match_percent,
)

SR = 16000


def sine(seconds: float, freq: float = 220.0, amp: float = 0.3) -> np.ndarray:
    t = np.arange(int(seconds * SR)) / SR
    return (amp * np.sin(2 * math.pi * freq * t)).astype(np.float32)


def silence(seconds: float) -> np.ndarray:
    return np.zeros(int(seconds * SR), dtype=np.float32)


def make_words(spans: list[tuple[float, float, str]]) -> list[dict]:
    return [{"word": text, "start": start, "end": end} for start, end, text in spans]


def test_sentence_units_split_on_punctuation_and_pauses():
    words = make_words([
        (0.0, 0.4, "Hello"),
        (0.4, 0.8, "there."),
        (1.6, 2.0, "A"),
        (2.0, 2.4, "new"),
        (2.4, 2.8, "sentence"),
        (4.0, 4.4, "After"),
        (4.4, 4.8, "a"),
        (4.8, 5.2, "pause."),
    ])
    units = sentence_units(words, gap_sec=0.55)
    assert [len(u) for u in units] == [2, 3, 3]
    assert units[0][-1]["word"] == "there."


def test_build_clips_stays_in_range_and_cuts_on_words():
    # 12 sentences of 4 words each, ~1.5 s per sentence, 0.5 s between.
    words: list[dict] = []
    t = 0.0
    for sentence in range(12):
        for word in range(4):
            words.append({"word": f"w{sentence}_{word}", "start": round(t, 2), "end": round(t + 0.3, 2)})
            t += 0.35
        words[-1]["word"] += "."
        t += 0.5
    clips = build_clips(words, min_sec=8.0, max_sec=15.0)
    assert clips, "expected at least one clip"
    for clip in clips:
        assert 8.0 <= clip["duration"] <= 15.0, clip
        # Every clip starts and ends on a real word time.
        assert any(abs(w["start"] - clip["start"]) < 1e-6 for w in words)
        assert any(abs(w["end"] - clip["end"]) < 1e-6 for w in words)
        assert clip["text"]
        assert clip["words"][0]["start"] == clip["start"]
        assert clip["words"][-1]["end"] == clip["end"]


def test_build_clips_splits_one_long_sentence_at_word_boundaries():
    # One sentence, 40 s, no punctuation: still cut into 8-15 s windows.
    words = []
    t = 0.0
    for i in range(100):
        words.append({"word": f"word{i}", "start": round(t, 2), "end": round(t + 0.35, 2)})
        t += 0.4
    clips = build_clips(words, min_sec=8.0, max_sec=15.0)
    assert len(clips) >= 2
    assert all(8.0 <= c["duration"] <= 15.0 for c in clips)
    assert all(c["text"] for c in clips)
    # Windows advance forward and stay inside the sample.
    assert clips[0]["start"] == 0.0
    assert clips[0]["start"] < clips[1]["start"]


def test_build_clips_drops_a_too_short_tail():
    words = make_words([
        (0.0, 0.4, "One."),
        (0.5, 0.9, "Two."),
        (1.0, 1.4, "Three."),
    ])
    assert build_clips(words, min_sec=8.0, max_sec=15.0) == []


def test_audio_metrics_finds_silence_and_level():
    audio = np.concatenate([sine(2.0, amp=0.12), silence(1.0), sine(2.0, amp=0.12)])
    metrics = audio_metrics(audio, SR)
    assert 0.8 <= metrics["longest_silence_sec"] <= 1.2
    assert -27.0 < metrics["rms_db"] < -17.0
    assert metrics["clipping"] == 0.0
    assert metrics["noise_floor_db"] < -60.0


def test_score_prefers_clean_speech_over_clipped_noise():
    clean = np.concatenate([sine(0.4) for _ in range(25)])  # 10 s at a good level
    clipped = np.clip(clean * 20.0, -1.0, 1.0)
    rng = np.random.default_rng(7)
    noisy = clean + (0.02 * rng.standard_normal(clean.shape)).astype(np.float32)

    clean_m = audio_metrics(clean, SR)
    clipped_m = audio_metrics(clipped, SR)
    noisy_m = audio_metrics(noisy, SR)

    clean_score, _, _ = score_signals(clean_m, word_count=25, duration=10.0)
    clipped_score, _, clipped_reasons = score_signals(clipped_m, word_count=25, duration=10.0)
    noisy_score, _, _ = score_signals(noisy_m, word_count=25, duration=10.0)

    assert clean_score > clipped_score
    assert clean_score > noisy_score
    assert clipped_reasons, "clipping should be reported as a reason"
    assert 0.0 <= clean_score <= 1.0


def test_score_penalizes_long_pauses_and_odd_speech_rate():
    quiet = np.concatenate([sine(1.0), silence(2.5), sine(1.0)])
    m = audio_metrics(quiet, SR)
    _, parts, reasons = score_signals(m, word_count=2, duration=4.5)
    assert parts["silence"] < 0.3
    assert reasons


def test_pick_roles_chooses_best_and_both_extremes():
    def cand(score, final, pitch_std, energy_std):
        metrics = {"energy_std_db": energy_std}
        pitch = {"pitch_std_hz": pitch_std}
        return {
            "score": score,
            "final_score": final,
            "metrics": metrics,
            "pitch": pitch,
            "expressiveness": expressiveness(metrics, pitch),
        }

    best = cand(0.90, 0.95, 12.0, 4.0)
    calm = cand(0.84, 0.80, 2.0, 1.0)
    energetic = cand(0.82, 0.78, 40.0, 9.0)
    mediocre = cand(0.50, 0.40, 1.0, 0.5)
    roles = pick_roles([mediocre, calm, energetic, best])
    assert roles["best"] is best
    assert roles["calm"] is calm
    assert roles["energetic"] is energetic


def test_word_match_percent_tolerates_punctuation_and_case():
    assert word_match_percent("The morning light came.", "the morning LIGHT came") == 100.0
    assert word_match_percent("one two three", "one two") < 90.0


def test_find_disfluencies_flags_fillers():
    assert find_disfluencies("Um, I think uh this is er good, you know.") == [
        "filler: um",
        "filler: uh",
        "filler: er",
        "filler: you know",
    ]


def test_find_disfluencies_flags_a_repeated_word():
    assert find_disfluencies("The the city slowly woke up.") == ["repeat: the"]


def test_find_disfluencies_flags_a_repeated_short_phrase():
    text = "We face some extraordinary some extraordinary choices today."
    assert find_disfluencies(text) == ["repeat: some extraordinary"]


def test_find_disfluencies_leaves_clean_speech_alone():
    assert find_disfluencies("The morning light came through the window.") == []


def test_pick_roles_skips_a_stumble_when_a_clean_clip_is_close():
    def cand(final, disfluencies=None):
        metrics = {"energy_std_db": 2.0}
        pitch = {"pitch_std_hz": 5.0}
        return {
            "score": final,
            "final_score": final,
            "metrics": metrics,
            "pitch": pitch,
            "expressiveness": expressiveness(metrics, pitch),
            "disfluencies": disfluencies or [],
        }

    stumbly = cand(0.95, ["repeat: some extraordinary"])
    clean = cand(0.83)  # within 0.15 of the stumble
    roles = pick_roles([stumbly, clean])
    assert roles["best"] is clean
    assert all(not c["disfluencies"] for c in roles.values() if c is not None)


def test_pick_roles_lets_a_clear_winner_stumble_through():
    def cand(final, disfluencies=None):
        metrics = {"energy_std_db": 2.0}
        pitch = {"pitch_std_hz": 5.0}
        return {
            "score": final,
            "final_score": final,
            "metrics": metrics,
            "pitch": pitch,
            "expressiveness": expressiveness(metrics, pitch),
            "disfluencies": disfluencies or [],
        }

    stumbly = cand(0.95, ["filler: um"])
    clean = cand(0.70)  # more than 0.15 worse
    roles = pick_roles([stumbly, clean])
    assert roles["best"] is stumbly
