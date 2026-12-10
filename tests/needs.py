"""Tests that need a package this machine may lack skip with the reason instead of erroring.

OpenCV (cv2) is a runtime dependency (pyproject.toml, requirements.txt) of the screen readers; a
Python without it (the macOS command-line tools' python3) cannot import the tool registry or the
perception modules. Those tests skip there and run wherever the dependency is installed (CI).
"""
import importlib.util
import unittest

CV2 = importlib.util.find_spec("cv2") is not None
CV2_WHY = ("OpenCV (cv2) is not installed in this Python: pip install opencv-python-headless "
           "(a runtime dependency in pyproject.toml)")


def require_cv2():
    """Call at the top of a test module that imports cv2 (directly or through the tool registry)."""
    if not CV2:
        raise unittest.SkipTest(CV2_WHY)


needs_cv2 = unittest.skipUnless(CV2, CV2_WHY)
