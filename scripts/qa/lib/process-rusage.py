"""Print cumulative CPU time and wakeups for same-user pids.

Usage: python3 -I process-rusage.py <pid>...
Output: one JSON object keyed by pid. Reads proc_pid_rusage(RUSAGE_INFO_V4),
the counters Activity Monitor's energy view is built from. `startedAt` is the
process start time in mach ticks, so a reader can tell a recycled pid apart.
"""

import ctypes
import json
import sys

_FIELDS = (
    "user_time", "system_time", "pkg_idle_wkups", "interrupt_wkups", "pageins",
    "wired_size", "resident_size", "phys_footprint", "proc_start_abstime",
    "proc_exit_abstime", "child_user_time", "child_system_time",
    "child_pkg_idle_wkups", "child_interrupt_wkups", "child_pageins",
    "child_elapsed_abstime", "diskio_bytesread", "diskio_byteswritten",
    "cpu_time_qos_default", "cpu_time_qos_maintenance", "cpu_time_qos_background",
    "cpu_time_qos_utility", "cpu_time_qos_legacy", "cpu_time_qos_user_initiated",
    "cpu_time_qos_user_interactive", "billed_system_time", "serviced_system_time",
    "logical_writes", "lifetime_max_phys_footprint", "instructions", "cycles",
    "billed_energy", "serviced_energy", "interval_max_phys_footprint",
    "runnable_time",
)


class _RusageInfoV4(ctypes.Structure):
    _fields_ = [("uuid", ctypes.c_uint8 * 16)] + [(name, ctypes.c_uint64) for name in _FIELDS]


class _Timebase(ctypes.Structure):
    _fields_ = [("numer", ctypes.c_uint32), ("denom", ctypes.c_uint32)]


def main(pids):
    system = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
    timebase = _Timebase()
    system.mach_timebase_info(ctypes.byref(timebase))
    result = {}
    for pid in pids:
        info = _RusageInfoV4()
        if system.proc_pid_rusage(pid, 4, ctypes.byref(info)) != 0:
            raise SystemExit(f"proc_pid_rusage failed for {pid}: errno {ctypes.get_errno()}")
        result[str(pid)] = {
            "cpuNs": (info.user_time + info.system_time) * timebase.numer // timebase.denom,
            "idleWakeups": info.pkg_idle_wkups,
            "interruptWakeups": info.interrupt_wkups,
            "startedAt": info.proc_start_abstime,
        }
    json.dump(result, sys.stdout)


if __name__ == "__main__":
    main([int(argument) for argument in sys.argv[1:]])
