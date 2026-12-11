"""warm_latentsync_worker resolves LatentSync steps: default 10, env override, errors."""

import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent))

import warm_latentsync_worker as w  # noqa: E402


def test_default_is_10():
    assert w.DEFAULT_STEPS == 10
    assert w.resolve_steps({}, env={}) == 10


def test_request_steps_are_used_when_no_env():
    assert w.resolve_steps({"steps": 20}, env={}) == 20


def test_env_overrides_request():
    assert w.resolve_steps({"steps": 6}, env={w.STEPS_ENV: "12"}) == 12


def test_env_bounds():
    assert w.resolve_steps(env={w.STEPS_ENV: "4"}) == 4
    assert w.resolve_steps(env={w.STEPS_ENV: "30"}) == 30


def test_bad_env_is_a_clear_error():
    with pytest.raises(w.StepsError, match="CIVICAVATAR_LATENTSYNC_STEPS"):
        w.resolve_steps(env={w.STEPS_ENV: "fast"})


def test_out_of_range_env_is_a_clear_error():
    with pytest.raises(w.StepsError, match="4-30"):
        w.resolve_steps(env={w.STEPS_ENV: "40"})


def test_bad_request_steps_is_a_clear_error():
    with pytest.raises(w.StepsError, match="request steps"):
        w.resolve_steps({"steps": "soon"}, env={})
