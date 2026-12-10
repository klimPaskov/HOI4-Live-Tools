"""Test plans for the testing mode: a coordinating agent's plan validated against the mod's files, run step by step
with the existing test tools, explored around what changed, and reported (modding-research TEST-PLAN-SPEC).

The format is `test_plan.schema.json` in this folder (shared with the native runtime). Entry points:
`validate.validate_plan`, `validate.derive`, `runner.Runner` and the Python server tool `hoi4_test` (Windows). The
native server has its own `hoi4_test` (native/src/testplan); there is no separate command line.
"""

from .modindex import build as build_index  # noqa: F401
from .validate import validate_plan, derive  # noqa: F401
