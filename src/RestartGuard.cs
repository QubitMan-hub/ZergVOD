// Caps how often the recorder restarts itself, so a problem can never turn into a restart loop.
using System;

namespace ZergVOD
{
    /// Caps how often the recorder restarts itself: backoff between restarts and at most Max in WindowMs.
    /// After that it stops restarting (and says so once) until Albion is started again.
    class RestartGuard
    {
        public int Max = 3, WindowMs = 10 * 60000, BaseDelayMs = 5000;
        readonly System.Collections.Generic.List<int> times = new System.Collections.Generic.List<int>();
        int next;
        public bool Tripped { get; private set; }
        public int Count { get { return times.Count; } }

        /// True if a restart may happen now. False while backing off, or for good once tripped.
        public bool Allow(int now)
        {
            if (Tripped || (times.Count > 0 && now - next < 0)) return false;
            times.RemoveAll(x => now - x > WindowMs);
            if (times.Count >= Max) { Tripped = true; return false; }
            times.Add(now);
            next = now + BaseDelayMs * (1 << Math.Min(times.Count - 1, 4));
            return true;
        }

        public void Reset() { times.Clear(); Tripped = false; next = 0; }
    }
}
