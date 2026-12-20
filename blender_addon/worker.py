"""Background worker threads + main-thread result pump for the add-on.

Network calls and file downloads run on daemon worker threads. Results are
delivered back on Blender's main thread by ``drain`` which is registered as a
persistent ``bpy.app.timers`` callback. Only main-thread callbacks touch
``bpy.data``.
"""

from __future__ import annotations

import queue
import threading
import traceback

_tasks: "queue.Queue[tuple[int, object]]" = queue.Queue()
_results: "queue.Queue[tuple[int, object, BaseException | None]]" = queue.Queue()
_callbacks: dict[int, tuple[object, object]] = {}
_lock = threading.Lock()
_counter = 0
_workers: list[threading.Thread] = []
_timer_active = False


def _ensure_workers() -> None:
    global _workers
    if any(thread.is_alive() for thread in _workers):
        return
    _workers = []
    for i in range(2):
        thread = threading.Thread(
            target=_loop, name=f"localstudio-worker-{i}", daemon=True
        )
        thread.start()
        _workers.append(thread)


def _loop() -> None:
    while True:
        request_id, fn = _tasks.get()
        try:
            result = fn()
            error = None
        except BaseException as exc:  # noqa: BLE001 - forwarded to the UI callback
            result = None
            error = exc
        _results.put((request_id, result, error))


def submit(fn, on_success=None, on_error=None) -> int:
    """Run ``fn`` on a worker thread; callbacks run later in ``drain``."""
    global _counter
    _ensure_workers()
    with _lock:
        _counter += 1
        request_id = _counter
        _callbacks[request_id] = (on_success, on_error)
    _tasks.put((request_id, fn))
    return request_id


def cancel(request_id: int) -> None:
    with _lock:
        _callbacks.pop(request_id, None)


def drain() -> float | None:
    """Timer callback: dispatch finished worker results on the main thread."""
    while True:
        try:
            request_id, result, error = _results.get_nowait()
        except queue.Empty:
            break
        with _lock:
            callbacks = _callbacks.pop(request_id, None)
        if not callbacks:
            continue
        on_success, on_error = callbacks
        try:
            if error is not None:
                if on_error is not None:
                    on_error(error)
                else:
                    print(f"[Local Studio] background task failed: {error}")
            elif on_success is not None:
                on_success(result)
        except Exception:  # noqa: BLE001 - never break the timer loop
            traceback.print_exc()
    return 0.1 if _timer_active else None


def start_timer() -> None:
    global _timer_active
    import bpy

    _ensure_workers()
    _timer_active = True
    try:
        if not bpy.app.timers.is_registered(drain):
            bpy.app.timers.register(drain, first_interval=0.1, persistent=True)
    except Exception:
        traceback.print_exc()


def stop_timer() -> None:
    global _timer_active
    try:
        import bpy

        _timer_active = False
        if bpy.app.timers.is_registered(drain):
            bpy.app.timers.unregister(drain)
    except Exception:
        _timer_active = False
    with _lock:
        _callbacks.clear()
