"""The Hearts of Iron IV window: discovery by process image, client geometry, focus and pinning.

Matching by owning process (hoi4.exe) avoids false hits such as an Explorer window opened on the game folder,
whose title is also "Hearts of Iron IV". All public coordinates are frame pixels: the pixels of the picture that
capture and OCR return. That equals the client area (the usual case) or, when the capture comes back smaller than the
client (a 2560x1440 window captured as 1920x1080, issue #27), the same picture at a smaller size. to_screen() scales
frame points up to the client and refuses anything outside the frame, which is how "act only inside the HOI4 window"
is enforced.
"""

import os
import time

from ..errors import GameNotRunning, ToolError
from . import win32


class GameWindow:
    def __init__(self, process_name="hoi4.exe", title_prefix="Hearts of Iron IV", pin=True,
                 process_backend=None, expected_identity=None, window_id=None):
        from . import current
        self.process_backend = process_backend or current()
        self._identity = expected_identity
        self._requested_window_id = window_id
        self.process_name = process_name.lower()
        self.title_prefix = title_prefix
        self.pin = pin
        self.hwnd = window_id
        self.pid = expected_identity.pid if expected_identity else None
        self.frame = None                      # (w, h) of the last captured picture

    def bind_identity(self, identity):
        if self._identity is not None and self._identity != identity:
            raise ToolError("window is already bound to a different process identity")
        self._identity = identity
        self.pid = identity.pid

    # ------------------------------------------------------------------ discovery
    def find(self):
        """Locate the top-level visible window owned by hoi4.exe. Returns hwnd or None."""
        win32.set_dpi_awareness()
        if self._identity is not None:
            try:
                current = self.process_backend.capture_process_identity(self._identity.pid)
            except (OSError, RuntimeError):
                if win32.pid_alive(self._identity.pid):
                    raise
                current = None
            if current is None:
                # The bound game exited: it has no window, and forgetting it lets a relaunch bind the new process
                # (bind_identity refuses a second identity while one is held).
                self._identity = None
                self.hwnd = self.pid = None
            elif current != self._identity:
                raise ToolError("game process identity changed; refusing to reuse its window",
                                {"error": "process_identity_changed", "pid": self._identity.pid})
        if (self.hwnd and win32.user32.IsWindow(self.hwnd) and win32.pid_alive(self.pid)
                and win32.window_pid(self.hwnd) == self.pid):
            return self.hwnd
        self.hwnd = self.pid = None
        pids = {self._identity.pid} if self._identity else set(win32.find_processes(self.process_name))
        if not pids:
            return None
        best = None
        for h in win32.enum_windows():
            if self._requested_window_id is not None and h != self._requested_window_id:
                continue
            pid = win32.window_pid(h)
            if pid not in pids:
                continue
            title = win32.window_text(h)
            x, y, w, hh = win32.client_rect(h)
            score = (title.startswith(self.title_prefix), w * hh)
            if best is None or score > best[0]:
                best = (score, h, pid)
        if best:
            _, self.hwnd, self.pid = best
            identity = self.process_backend.capture_process_identity(self.pid)
            if identity is None or (self._identity is not None and identity != self._identity):
                raise ToolError("cannot verify game process identity during window discovery")
            self._identity = identity
        return self.hwnd

    def process_ids(self):
        return win32.find_processes(self.process_name)

    @property
    def identity(self):
        """The exact process bound by find(), including its creation time."""
        return self._identity

    def require(self):
        if not self.find():
            raise GameNotRunning("Hearts of Iron IV is not running (no hoi4.exe window). Use hoi4_launch first.")
        return self.hwnd

    # ------------------------------------------------------------------ geometry
    def client(self):
        """(x, y, w, h) of the client area in screen pixels."""
        return win32.client_rect(self.require())

    def note_frame(self, w, h):
        """Record the size of the picture the capturer returned. Coordinates read from it are in this space."""
        self.frame = (int(w), int(h))

    def frame_scale(self):
        """(sx, sy): client pixels per frame pixel. (1, 1) unless the capture has the client's shape at another size."""
        if not self.frame or not self.frame[0] or not self.frame[1]:
            return 1.0, 1.0
        _, _, cw, ch = self.client()
        fw, fh = self.frame
        if (cw, ch) == (fw, fh) or not cw or not ch:
            return 1.0, 1.0
        if abs((cw / ch) - (fw / fh)) > 0.03 * (cw / ch):
            return 1.0, 1.0                     # not the same picture (a crop): never stretch it
        return cw / fw, ch / fh

    def size(self):
        """(w, h) of the coordinate space every tool works in: the frame when one was captured, else the client."""
        _, _, w, h = self.client()
        if self.frame and self.frame_scale() != (1.0, 1.0):
            return self.frame
        return w, h

    def to_screen(self, x, y, clamp=False):
        cx, cy, _, _ = self.client()
        w, h = self.size()
        if not (0 <= x < w and 0 <= y < h):
            if clamp:
                x, y = min(max(0, x), w - 1), min(max(0, y), h - 1)
            else:
                raise ToolError(f"point ({x}, {y}) is outside the game client area {w}x{h}",
                                {"client_size": [w, h]})
        sx, sy = self.frame_scale()
        return int(cx + round(x * sx)), int(cy + round(y * sy))

    def make_visible(self, sx, sy, margin=24, bottom_margin=72):
        """Move the window when the screen point (sx, sy) lies outside the desktop, which happens when the game window
        is larger than the screen (a 2560x1440 window on a 1920x1080 display: the START button was off screen and the
        cursor stopped at the corner, seen live on 1.19.4.2). The bottom margin keeps clear of the taskbar. Returns the
        screen point after the move. A window that fits is never moved."""
        g = win32.user32.GetSystemMetrics
        vx, vy, vw, vh = g(76), g(77), g(78), g(79)
        lo_x, hi_x = vx + margin, vx + vw - margin
        lo_y, hi_y = vy + margin, vy + vh - bottom_margin
        dx = lo_x - sx if sx < lo_x else (hi_x - sx if sx > hi_x else 0)
        dy = lo_y - sy if sy < lo_y else (hi_y - sy if sy > hi_y else 0)
        if not dx and not dy:
            return sx, sy
        hwnd = self.require()
        wx, wy, _, _ = win32.window_rect(hwnd)
        win32.move_window(hwnd, wx + dx, wy + dy)
        time.sleep(0.3)
        return sx + dx, sy + dy

    def from_screen(self, sx, sy):
        cx, cy, _, _ = self.client()
        fx, fy = self.frame_scale()
        return (sx - cx) / fx, (sy - cy) / fy

    def title(self):
        return win32.window_text(self.require())

    def monitor(self):
        return win32.monitor_of(self.require())

    # ------------------------------------------------------------------ focus
    def is_foreground(self):
        h = self.find()
        return bool(h) and win32.foreground() == h

    def ensure_foreground(self):
        """Focus the game; abort (instead of typing into another app) when Windows refuses."""
        h = self.require()
        identity = self.identity
        deadline = time.monotonic() + 20
        for attempt in range(4):              # Windows refuses now and then (another app just took focus)
            fg = win32.foreground()
            # A toast temporarily owns focus. Do not send even the focus helper's
            # synthetic Alt key while it is on top, or replay an entire action.
            while fg and fg != h and win32.window_text(fg).strip().casefold() in (
                    "new notification", "нове сповіщення", "новое уведомление"):
                left = deadline - time.monotonic()
                if left <= 0:
                    raise ToolError("A Windows notification is still in front of the game. No input was sent.",
                                    {"error": "notification_in_front"})
                time.sleep(min(left, 0.25))
                if self.require() != h or self.identity != identity:
                    raise ToolError("The game window changed while waiting for a notification. No input was sent.")
                fg = win32.foreground()
            if fg == h:
                break
            if fg and win32.window_text(fg).casefold().startswith("error.log"):
                self.close_notepad_logs(only=fg)
            win32.focus(h)
            time.sleep(0.2 + 0.4 * attempt)
        if win32.foreground() != h:
            fg = win32.foreground()
            raise ToolError("could not bring Hearts of Iron IV to the foreground; refusing to send input to "
                            f"'{win32.window_text(fg)}'", {"foreground": win32.window_text(fg)})
        if self.pin:
            self.pin_client()

    def pin_client(self):
        """Keep the client area at the screen's top-left (title bar off-screen) when the window is windowed and
        fits the monitor. Other desktop tools on this machine use the same placement."""
        h = self.require()
        cx, cy, w, hh = win32.client_rect(h)
        _, (ml, mt, mr, mb) = win32.monitor_of(h)
        if (cx, cy) == (ml, mt) or w > mr - ml or hh > mb - mt:
            return False
        wx, wy, _, _ = win32.window_rect(h)
        win32.move_window(h, ml - (cx - wx), mt - (cy - wy))
        time.sleep(0.3)
        return True

    def close_notepad_logs(self, only=None):
        """Close only a clean error.log window that this exact game opened in Notepad."""
        closed = []
        if not self.find() or not self.identity:
            return closed
        game = self.identity
        children = win32.find_processes("notepad.exe", parent_pid=game.pid)
        if not children:
            return closed
        for h in ([only] if only else win32.enum_windows()):
            pid = win32.window_pid(h)
            title = win32.window_text(h)
            if pid not in children or not title.casefold().startswith(("error.log - ", "error.log – ")):
                continue
            try:
                editor = self.process_backend.capture_process_identity(pid)
                if (editor.creation_time < game.creation_time
                        or os.path.basename(editor.executable_path).casefold() != "notepad.exe"
                        or self.process_backend.capture_process_identity(game.pid) != game
                        or self.process_backend.capture_process_identity(pid) != editor):
                    continue
            except (OSError, RuntimeError):
                continue
            if win32.window_pid(h) == pid and win32.window_text(h) == title and win32.post_close(h):
                closed.append(title)
        return closed
