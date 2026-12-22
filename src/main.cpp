// One-shot tuner: applies nice, scheduler, CPU affinity and I/O priority to
// selected system tasks, writes a log, and exits.
//
// Usage: task_optimizer [log_dir]

#include <dirent.h>
#include <sched.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <unistd.h>

#include <algorithm>
#include <cerrno>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <ctime>
#include <initializer_list>
#include <string>
#include <string_view>
#include <vector>

namespace {

constexpr const char* kDefaultLogDir = "/data/adb/modules/task_optimizer/logs";

// /proc/<pid>/comm holds at most 15 characters (TASK_COMM_LEN - 1) for user
// processes, and for kernel threads too on older kernels.
constexpr size_t kMaxCommLength = 15;

enum class Cores { kPerformance, kEfficiency };

struct Policy {
    const char* label;
    std::initializer_list<std::string_view> tasks;
    Cores cores;
    int nice;         // Ignored when rt_priority is set.
    int rt_priority;  // SCHED_FIFO priority, 0 to keep the current scheduler.
    bool idle_io;
};

// zygote is left out on purpose: apps are forked from it and would inherit its
// nice value and affinity.
const Policy kPolicies[] = {
    {"high priority",
     {"servicemanager", "system_server", "surfaceflinger", "composer", "kblockd", "writeback"},
     Cores::kPerformance,
     -10,
     0,
     false},
    {"real-time",
     {"kgsl_worker_thread", "crtc_commit", "crtc_event", "pp_event", "fts_wq", "nvt_ts_work"},
     Cores::kPerformance,
     0,
     50,
     false},
    {"background", {"f2fs_gc", "wlan_logging_th"}, Cores::kEfficiency, 5, 0, true},
};

FILE* g_log = stderr;

__attribute__((format(printf, 1, 2))) void Log(const char* format, ...) {
    char timestamp[32] = "";
    const time_t now = time(nullptr);
    tm local{};
    if (localtime_r(&now, &local) != nullptr) {
        strftime(timestamp, sizeof(timestamp), "%Y-%m-%d %H:%M:%S", &local);
    }
    fprintf(g_log, "[%s] ", timestamp);
    va_list args;
    va_start(args, format);
    vfprintf(g_log, format, args);
    va_end(args);
    fputc('\n', g_log);
}

// Starts a new log and keeps the previous run as main.log.old.
bool OpenLog(const std::string& dir) {
    if (mkdir(dir.c_str(), 0755) != 0 && errno != EEXIST) return false;
    const std::string path = dir + "/main.log";
    rename(path.c_str(), (path + ".old").c_str());
    FILE* file = fopen(path.c_str(), "we");
    if (file == nullptr) return false;
    g_log = file;
    return true;
}

// Reads up to the first newline or NUL, which suits both comm and cmdline.
std::string ReadFirstField(const std::string& path) {
    char buffer[256] = "";
    if (FILE* file = fopen(path.c_str(), "re")) {
        const size_t length = fread(buffer, 1, sizeof(buffer) - 1, file);
        buffer[length] = '\0';
        fclose(file);
    }
    buffer[strcspn(buffer, "\n")] = '\0';
    return buffer;
}

// Lists the numeric entries of a /proc directory (PIDs or TIDs).
std::vector<pid_t> ListIds(const std::string& path) {
    std::vector<pid_t> ids;
    DIR* dir = opendir(path.c_str());
    if (dir == nullptr) return ids;
    while (const dirent* entry = readdir(dir)) {
        char* end = nullptr;
        const long id = strtol(entry->d_name, &end, 10);
        if (id > 0 && *end == '\0') ids.push_back(static_cast<pid_t>(id));
    }
    closedir(dir);
    return ids;
}

struct Topology {
    cpu_set_t performance;
    cpu_set_t efficiency;
    bool heterogeneous = false;
};

// Reads one value per core; empty if any core does not report it.
std::vector<long> ReadPerCore(const char* attribute) {
    std::vector<long> values;
    const long count = std::min<long>(sysconf(_SC_NPROCESSORS_CONF), CPU_SETSIZE);
    for (long cpu = 0; cpu < count; ++cpu) {
        const long value = atol(
            ReadFirstField("/sys/devices/system/cpu/cpu" + std::to_string(cpu) + "/" + attribute)
                .c_str());
        if (value <= 0) return {};
        values.push_back(value);
    }
    return values;
}

// The slowest cluster is "efficiency" and everything above it "performance".
// This is relative, so it holds however fast a SoC's little cores are.
Topology DetectTopology() {
    Topology topology;
    CPU_ZERO(&topology.performance);
    CPU_ZERO(&topology.efficiency);

    for (const char* attribute : {"cpu_capacity", "cpufreq/cpuinfo_max_freq"}) {
        const std::vector<long> values = ReadPerCore(attribute);
        if (values.empty()) continue;
        const auto [slowest, fastest] = std::minmax_element(values.begin(), values.end());
        if (*slowest == *fastest) continue;

        for (size_t cpu = 0; cpu < values.size(); ++cpu) {
            CPU_SET(cpu, values[cpu] == *slowest ? &topology.efficiency : &topology.performance);
        }
        topology.heterogeneous = true;
        Log("CPU clusters from %s: %d performance, %d efficiency", attribute,
            CPU_COUNT(&topology.performance), CPU_COUNT(&topology.efficiency));
        return topology;
    }
    Log("No distinct CPU clusters found, leaving affinity unchanged");
    return topology;
}

struct Process {
    pid_t pid;
    std::string comm;
    std::string executable;  // Base name, empty for kernel threads and apps.
};

std::vector<Process> ListProcesses() {
    std::vector<Process> processes;
    for (const pid_t pid : ListIds("/proc")) {
        const std::string dir = "/proc/" + std::to_string(pid);
        Process process{pid, ReadFirstField(dir + "/comm"), ""};
        // Kernel workers move between queues, so tuning one affects unrelated work.
        if (process.comm.empty() || process.comm.rfind("kworker/", 0) == 0) continue;
        // Native daemons have a path here. Apps have a package name, which must
        // not be matched against task names.
        const std::string argv0 = ReadFirstField(dir + "/cmdline");
        if (!argv0.empty() && argv0[0] == '/') {
            process.executable = argv0.substr(argv0.rfind('/') + 1);
        }
        processes.push_back(std::move(process));
    }
    return processes;
}

bool Matches(const Process& process, std::string_view task) {
    return process.comm.find(task.substr(0, kMaxCommLength)) != std::string::npos ||
           process.executable.find(task) != std::string::npos;
}

struct Stats {
    int applied = 0;
    int skipped = 0;
    int failed = 0;
};

void Record(Stats& stats, const char* operation, pid_t tid, bool success, bool may_skip = false) {
    const int error = errno;
    if (success) {
        ++stats.applied;
    } else if (error == ESRCH || may_skip) {
        ++stats.skipped;
    } else {
        ++stats.failed;
        Log("  %s failed for TID %d: %s", operation, tid, strerror(error));
    }
}

void Apply(const Policy& policy, const Topology& topology, pid_t tid, Stats& stats) {
    if (policy.rt_priority > 0) {
        sched_param param{};
        param.sched_priority = policy.rt_priority;
        Record(stats, "sched_setscheduler", tid, sched_setscheduler(tid, SCHED_FIFO, &param) == 0);
    } else {
        Record(stats, "setpriority", tid, setpriority(PRIO_PROCESS, tid, policy.nice) == 0);
    }

    if (topology.heterogeneous) {
        const cpu_set_t& mask =
            policy.cores == Cores::kPerformance ? topology.performance : topology.efficiency;
        const bool success = sched_setaffinity(tid, sizeof(mask), &mask) == 0;
        // The mask is never empty, so EINVAL means the kernel or a cpuset pins this task.
        Record(stats, "sched_setaffinity", tid, success, errno == EINVAL);
    }

    if (policy.idle_io) {
        constexpr int kWhoProcess = 1;
        constexpr int kIdleClass = 3 << 13;
        Record(stats, "ioprio_set", tid,
               syscall(SYS_ioprio_set, kWhoProcess, tid, kIdleClass) == 0);
    }
}

}  // namespace

int main(int argc, char** argv) {
    const std::string log_dir = argc > 1 ? argv[1] : kDefaultLogDir;
    if (!OpenLog(log_dir)) {
        fprintf(stderr, "Cannot write logs to %s: %s\n", log_dir.c_str(), strerror(errno));
    }

    Log("Core Task Optimizer started");
    const Topology topology = DetectTopology();
    const std::vector<Process> processes = ListProcesses();
    Stats stats;

    for (const Policy& policy : kPolicies) {
        Log("Applying %s policy", policy.label);
        for (const std::string_view task : policy.tasks) {
            int matches = 0;
            for (const Process& process : processes) {
                if (!Matches(process, task)) continue;
                ++matches;
                const auto tids = ListIds("/proc/" + std::to_string(process.pid) + "/task");
                Log("  %.*s: PID %d (%s), %zu threads", static_cast<int>(task.size()), task.data(),
                    process.pid, process.comm.c_str(), tids.size());
                for (const pid_t tid : tids) Apply(policy, topology, tid, stats);
            }
            if (matches == 0) {
                Log("  %.*s: not running", static_cast<int>(task.size()), task.data());
            }
        }
    }

    Log("Done: %d applied, %d skipped, %d failed", stats.applied, stats.skipped, stats.failed);
    return stats.applied > 0 ? 0 : 1;
}
