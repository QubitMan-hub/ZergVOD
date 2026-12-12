// WASAPI capture: system loopback, per-process loopback (Win10 2004+), microphone.
// Everything is converted by Windows to 48 kHz / stereo / s16 (AUTOCONVERTPCM) and pushed
// to ffmpeg through named pipes at a wall-clock pace (silence is inserted when an app is quiet),
// so every track stays in sync with the video regardless of what the apps are doing.
using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Pipes;
using System.Runtime.InteropServices;
using System.Threading;

namespace ZergVOD
{
    [ComImport, Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IMMDeviceEnumerator
    {
        void EnumAudioEndpoints(int dataFlow, int stateMask, out IntPtr devices);
        IMMDevice GetDefaultAudioEndpoint(int dataFlow, int role);
    }

    [ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")]
    class MMDeviceEnumeratorCo { }

    [ComImport, Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IMMDevice
    {
        [return: MarshalAs(UnmanagedType.IUnknown)]
        object Activate(ref Guid iid, int clsCtx, IntPtr activationParams);
        void OpenPropertyStore(int access, out IntPtr store);
        void GetId([MarshalAs(UnmanagedType.LPWStr)] out string id);
    }

    [ComImport, Guid("1CB9AD4C-DBFA-4c32-B178-C2F568A703B2"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAudioClient
    {
        void Initialize(int shareMode, int streamFlags, long bufferDuration, long periodicity, IntPtr format, IntPtr sessionGuid);
        uint GetBufferSize();
        long GetStreamLatency();
        uint GetCurrentPadding();
        [PreserveSig] int IsFormatSupported(int shareMode, IntPtr format, out IntPtr closest);
        IntPtr GetMixFormat();
        void GetDevicePeriod(out long def, out long min);
        void Start();
        void Stop();
        void Reset();
        void SetEventHandle(IntPtr handle);
        [return: MarshalAs(UnmanagedType.IUnknown)]
        object GetService(ref Guid iid);
    }

    [ComImport, Guid("C8ADBD64-E71E-48a0-A4DE-185C395CD317"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAudioCaptureClient
    {
        [PreserveSig] int GetBuffer(out IntPtr data, out int frames, out int flags, out long devPos, out long qpcPos);
        [PreserveSig] int ReleaseBuffer(int frames);
        [PreserveSig] int GetNextPacketSize(out int frames);
    }

    [ComImport, Guid("72A22D78-CDE4-431D-B8CC-843A71199B6D"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IActivateAudioInterfaceAsyncOperation
    {
        void GetActivateResult(out int hr, [MarshalAs(UnmanagedType.IUnknown)] out object iface);
    }

    [ComImport, Guid("41D949AB-9862-444A-80F6-C261334DA5EB"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IActivateAudioInterfaceCompletionHandler
    {
        void ActivateCompleted(IActivateAudioInterfaceAsyncOperation op);
    }

    [ComImport, Guid("94ea2b94-e9cc-49e0-c0ff-ee64ca8f5b90"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAgileObject { }

    [ComVisible(true), ClassInterface(ClassInterfaceType.None)]
    class ActivationHandler : IActivateAudioInterfaceCompletionHandler, IAgileObject
    {
        public readonly ManualResetEvent Done = new ManualResetEvent(false);
        public void ActivateCompleted(IActivateAudioInterfaceAsyncOperation op) { Done.Set(); }
    }

    /// Stores PCM at the time the device captured it. Process loopback and endpoint
    /// loopback deliver different-sized batches, even when they contain the same sound.
    class PcmBuffer
    {
        const int Rate = 48000, Bpf = 4, Capacity = Rate * 2;
        readonly byte[] ring = new byte[Capacity * Bpf];
        readonly object lk = new object();
        long oldest, end;

        public static long NowFrame()
        {
            return (long)(System.Diagnostics.Stopwatch.GetTimestamp() * (double)Rate / System.Diagnostics.Stopwatch.Frequency);
        }

        void Store(long frame, int count, IntPtr data, bool silence)
        {
            int offset = (int)(frame % Capacity) * Bpf;
            int bytes = count * Bpf;
            int first = Math.Min(bytes, ring.Length - offset);
            if (silence)
            {
                Array.Clear(ring, offset, first);
                Array.Clear(ring, 0, bytes - first);
            }
            else
            {
                Marshal.Copy(data, ring, offset, first);
                if (bytes > first) Marshal.Copy(IntPtr.Add(data, first), ring, 0, bytes - first);
            }
        }

        public void Write(IntPtr data, int frames, int flags, long qpc100ns)
        {
            long now = NowFrame();
            long start = (long)Math.Round(qpc100ns * (Rate / 10000000.0));
            lock (lk)
            {
                if ((flags & 4) != 0 || start <= 0 || Math.Abs(now - start) > Capacity)
                    start = end != 0 && Math.Abs(now - end) < Rate / 5 ? end : now - frames;
                if (Math.Abs(start - end) <= 2) start = end; // rounding between device and PCM clocks
                if (frames > Capacity)
                {
                    int skip = frames - Capacity;
                    data = IntPtr.Add(data, skip * Bpf);
                    start += skip;
                    frames = Capacity;
                }
                if (end == 0 || start >= end + Capacity) oldest = end = start;
                if (start > end) Store(end, (int)(start - end), IntPtr.Zero, true);
                int overlap = (int)Math.Min(frames, Math.Max(0, end - start));
                if (overlap == frames) return;
                Store(start + overlap, frames - overlap, IntPtr.Add(data, overlap * Bpf), (flags & 2) != 0);
                end = start + frames;
                oldest = Math.Max(oldest, end - Capacity);
            }
        }

        /// The caller supplies a zeroed block; missing or silent devices stay silent.
        public void Read(byte[] dst, long start)
        {
            lock (lk)
            {
                long from = Math.Max(start, oldest), to = Math.Min(start + dst.Length / Bpf, end);
                if (to <= from) return;
                int bytes = (int)(to - from) * Bpf, offset = (int)(from % Capacity) * Bpf;
                int dstOffset = (int)(from - start) * Bpf, first = Math.Min(bytes, ring.Length - offset);
                Buffer.BlockCopy(ring, offset, dst, dstOffset, first);
                if (bytes > first) Buffer.BlockCopy(ring, 0, dst, dstOffset + first, bytes - first);
            }
        }

        public void Clear() { lock (lk) { oldest = end = 0; } }
    }
    enum SourceKind { SystemLoopback, Process, Microphone }

    class CaptureSource
    {
        public readonly string Name;
        public readonly PcmBuffer Buffer = new PcmBuffer();
        readonly SourceKind kind;
        readonly Func<int> findPid;
        Thread thread;
        volatile bool stop;
        public volatile string Status = "idle";

        static Guid IID_IAudioClient = new Guid("1CB9AD4C-DBFA-4c32-B178-C2F568A703B2");
        static Guid IID_IAudioCaptureClient = new Guid("C8ADBD64-E71E-48a0-A4DE-185C395CD317");

        const int AUDCLNT_STREAMFLAGS_LOOPBACK = 0x00020000;
        const int AUDCLNT_STREAMFLAGS_EVENTCALLBACK = 0x00040000;
        const int AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM = unchecked((int)0x80000000);
        const int AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY = 0x08000000;

        [DllImport("Mmdevapi.dll", ExactSpelling = true, PreserveSig = false)]
        static extern void ActivateAudioInterfaceAsync([MarshalAs(UnmanagedType.LPWStr)] string path,
            [MarshalAs(UnmanagedType.LPStruct)] Guid riid, IntPtr activationParams,
            IActivateAudioInterfaceCompletionHandler handler, out IActivateAudioInterfaceAsyncOperation op);

        public CaptureSource(string name, SourceKind kind, Func<int> findPid)
        {
            Name = name; this.kind = kind; this.findPid = findPid;
        }

        public void Start()
        {
            stop = false;
            thread = new Thread(Run) { IsBackground = true, Name = "cap-" + Name, Priority = ThreadPriority.AboveNormal };
            thread.SetApartmentState(ApartmentState.MTA);
            thread.Start();
        }

        public void Stop()
        {
            stop = true;
            if (thread != null) thread.Join(2000);
        }

        static IntPtr MakeFormat()
        {
            IntPtr p = Marshal.AllocCoTaskMem(18);
            Marshal.WriteInt16(p, 0, 1);       // WAVE_FORMAT_PCM
            Marshal.WriteInt16(p, 2, 2);       // channels
            Marshal.WriteInt32(p, 4, 48000);   // rate
            Marshal.WriteInt32(p, 8, 192000);  // bytes/s
            Marshal.WriteInt16(p, 12, 4);      // block align
            Marshal.WriteInt16(p, 14, 16);     // bits
            Marshal.WriteInt16(p, 16, 0);
            return p;
        }

        /// The current default device's id, so a switch (headset plugged in, speakers chosen) is followed.
        internal static string DefaultId(int dataFlow)
        {
            try
            {
                var en = (IMMDeviceEnumerator)new MMDeviceEnumeratorCo();
                IMMDevice dev = en.GetDefaultAudioEndpoint(dataFlow, 0);
                string id; dev.GetId(out id);
                Marshal.ReleaseComObject(dev); Marshal.ReleaseComObject(en);
                return id;
            }
            catch { return null; } // no device at all right now
        }

        static IAudioClient ActivateDevice(int dataFlow)
        {
            var en = (IMMDeviceEnumerator)new MMDeviceEnumeratorCo();
            IMMDevice dev = en.GetDefaultAudioEndpoint(dataFlow, 0);
            Guid iid = IID_IAudioClient;
            object o = dev.Activate(ref iid, 23, IntPtr.Zero);
            Marshal.ReleaseComObject(dev);
            Marshal.ReleaseComObject(en);
            return (IAudioClient)o;
        }

        static IAudioClient ActivateProcess(int pid)
        {
            // AUDIOCLIENT_ACTIVATION_PARAMS { type = PROCESS_LOOPBACK, pid, mode = INCLUDE_TARGET_PROCESS_TREE }
            IntPtr prm = Marshal.AllocHGlobal(12);
            Marshal.WriteInt32(prm, 0, 1);
            Marshal.WriteInt32(prm, 4, pid);
            Marshal.WriteInt32(prm, 8, 0);
            // PROPVARIANT { vt = VT_BLOB, blob = { cbSize, pBlobData } }
            int pv = IntPtr.Size == 8 ? 24 : 16;
            IntPtr prop = Marshal.AllocHGlobal(pv);
            for (int i = 0; i < pv; i++) Marshal.WriteByte(prop, i, 0);
            Marshal.WriteInt16(prop, 0, 65);
            Marshal.WriteInt32(prop, 8, 12);
            Marshal.WriteIntPtr(prop, IntPtr.Size == 8 ? 16 : 12, prm);
            try
            {
                var h = new ActivationHandler();
                IActivateAudioInterfaceAsyncOperation op;
                ActivateAudioInterfaceAsync("VAD\\Process_Loopback", IID_IAudioClient, prop, h, out op);
                if (!h.Done.WaitOne(5000)) throw new TimeoutException("process loopback activation timed out");
                int hr; object o;
                op.GetActivateResult(out hr, out o);
                Marshal.ReleaseComObject(op);
                if (hr < 0) Marshal.ThrowExceptionForHR(hr);
                return (IAudioClient)o;
            }
            finally { Marshal.FreeHGlobal(prop); Marshal.FreeHGlobal(prm); }
        }

        void Run()
        {
            while (!stop)
            {
                int pid = 0; string devId = null;
                IAudioClient ac = null; IAudioCaptureClient cc = null; IntPtr fmt = IntPtr.Zero;
                try
                {
                    int flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
                    if (kind == SourceKind.Process)
                    {
                        pid = findPid();
                        if (pid == 0) { Status = "not running"; Buffer.Clear(); Sleep(2000); continue; }
                        ac = ActivateProcess(pid);
                        flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM;
                    }
                    else if (kind == SourceKind.SystemLoopback) { devId = DefaultId(0); ac = ActivateDevice(0); flags |= AUDCLNT_STREAMFLAGS_LOOPBACK; }
                    else { devId = DefaultId(1); ac = ActivateDevice(1); }

                    fmt = MakeFormat();
                    ac.Initialize(0, flags, 2000000, 0, fmt, IntPtr.Zero);
                    using (var ev = new AutoResetEvent(false))
                    {
                        ac.SetEventHandle(ev.SafeWaitHandle.DangerousGetHandle());
                        Guid iid = IID_IAudioCaptureClient;
                        cc = (IAudioCaptureClient)ac.GetService(ref iid);
                        ac.Start();
                        Status = pid != 0 ? "capturing pid " + pid : "capturing";
                        Log.Info("audio " + Name + ": " + Status);
                        int nextCheck = Environment.TickCount + 2000;
                        while (!stop)
                        {
                            ev.WaitOne(20);
                            int frames;
                            while (cc.GetNextPacketSize(out frames) == 0 && frames > 0)
                            {
                                IntPtr data; int got, bf; long d1, d2;
                                int hr = cc.GetBuffer(out data, out got, out bf, out d1, out d2);
                                if (hr < 0) Marshal.ThrowExceptionForHR(hr);
                                if (hr != 0 || got == 0) break;
                                Buffer.Write(data, got, bf, d2);
                                cc.ReleaseBuffer(got);
                            }
                            if (Environment.TickCount - nextCheck > 0)
                            {
                                nextCheck = Environment.TickCount + 2000;
                                if (kind == SourceKind.Process) { if (findPid() != pid) break; } // app restarted or closed
                                else if (DefaultId(kind == SourceKind.SystemLoopback ? 0 : 1) != devId) { Log.Info("audio " + Name + ": default device changed, switching"); break; }
                            }
                        }
                        ac.Stop();
                    }
                }
                catch (Exception e)
                {
                    Status = "error";
                    Log.Info("audio " + Name + " error: " + e.Message);
                    Sleep(2000);
                }
                finally
                {
                    if (cc != null) Marshal.ReleaseComObject(cc);
                    if (ac != null) Marshal.ReleaseComObject(ac);
                    if (fmt != IntPtr.Zero) Marshal.FreeCoTaskMem(fmt);
                }
            }
        }

        void Sleep(int ms) { for (int i = 0; i < ms / 100 && !stop; i++) Thread.Sleep(100); }
    }

    /// One ffmpeg input. A thread waits for ffmpeg to connect, then drains a small queue.
    class PipeOut
    {
        public readonly string Path;
        readonly string name;
        readonly NamedPipeServerStream pipe;
        readonly Queue<byte[]> q = new Queue<byte[]>();
        readonly Stack<byte[]> spare = new Stack<byte[]>(4);
        public const int BlockFrames = 480; // 10 ms at 48 kHz
        readonly Thread thread;
        volatile bool connected, closed;

        public PipeOut(string name)
        {
            this.name = name;
            Path = "\\\\.\\pipe\\" + name;
            pipe = new NamedPipeServerStream(name, PipeDirection.Out, 1, PipeTransmissionMode.Byte, PipeOptions.None, 0, 1 << 16);
            thread = new Thread(Run) { IsBackground = true, Name = "pipe-" + name };
            thread.Start();
        }

        void Run()
        {
            try
            {
                pipe.WaitForConnection();
                if (closed) return;
                connected = true;
                while (true)
                {
                    byte[] b;
                    lock (q)
                    {
                        while (q.Count == 0 && !closed) Monitor.Wait(q);
                        if (closed) return;
                        b = q.Dequeue();
                    }
                    pipe.Write(b, 0, b.Length);
                    lock (q) { if (spare.Count < 4) spare.Push(b); }
                }
            }
            catch (Exception) { /* ffmpeg went away */ }
            finally { connected = false; }
        }

        public byte[] RentBlock()
        {
            byte[] block;
            lock (q)
            {
                if (spare.Count == 0) return new byte[BlockFrames * 4];
                block = spare.Pop();
            }
            Array.Clear(block, 0, block.Length); // a missing source must still produce silence
            return block;
        }

        public void Push(byte[] b)
        {
            lock (q)
            {
                if (closed) return;
                // ffmpeg stops reading audio while the game is minimized (no video to keep it in step with).
                // Hold up to 90 s so nothing is lost and A/V stay in sync; beyond that, drop the oldest.
                if (q.Count >= 9000) q.Dequeue();
                q.Enqueue(b);
                Monitor.Pulse(q);
            }
        }

        public void Close()
        {
            closed = true;
            lock (q) Monitor.Pulse(q);
            if (!connected)
            {
                try { using (var c = new NamedPipeClientStream(".", name, PipeDirection.In)) c.Connect(200); } catch { }
            }
            try { pipe.Dispose(); } catch { }
            thread.Join(1000);
        }
    }

    /// Owns the five capture sources and paces them into the five ffmpeg pipes.
    class AudioEngine
    {
        public const int Tracks = 5;
        public static readonly string[] TrackNames = { "Mix (all + mic)", "Albion", "Discord", "TeamSpeak", "Mic" };
        readonly CaptureSource sys, game, discord, ts, mic;
        readonly bool micInMix, vad;
        readonly int systemAdvanceFrames, gameAdvanceFrames;
        // comms timing (optional): who was talking when; levels only, never words
        public class Talk { public DateTime Start, End; public string Who; }
        readonly List<Talk> talk = new List<Talk>();
        readonly Talk[] open = new Talk[3];
        readonly long[] lastLoud = new long[3];
        static readonly string[] Talkers = { "Discord", "TeamSpeak", "You" };
        public readonly PipeOut[] Pipes = new PipeOut[Tracks];
        Thread pump;
        long originFrame;
        volatile bool stop;

        public AudioEngine(Config cfg, int fps)
        {
            micInMix = cfg.MicInMix;
            int systemMs, gameMs;
            AudioSync.Get(cfg, fps, out systemMs, out gameMs);
            systemAdvanceFrames = 48 * Math.Max(-200, Math.Min(200, systemMs));
            gameAdvanceFrames = 48 * Math.Max(-200, Math.Min(200, gameMs));
            vad = cfg.FeatComms;
            sys = new CaptureSource("system", SourceKind.SystemLoopback, null);
            game = new CaptureSource("albion", SourceKind.Process, delegate { return ProcessScan.FindRoot(cfg.GameExe); });
            discord = new CaptureSource("discord", SourceKind.Process, delegate { return ProcessScan.FindRoot(cfg.DiscordExe); });
            ts = new CaptureSource("teamspeak", SourceKind.Process, delegate { return ProcessScan.FindRoot(cfg.TeamSpeakExe); });
            mic = new CaptureSource("mic", SourceKind.Microphone, null);
            string tag = "zergvod_" + System.Diagnostics.Process.GetCurrentProcess().Id + "_" + Environment.TickCount;
            for (int i = 0; i < Tracks; i++) Pipes[i] = new PipeOut(tag + "_" + (i + 1));
        }

        public DateTime Start()
        {
            sys.Start(); game.Start(); discord.Start(); ts.Start(); mic.Start();
            stop = false;
            DateTime origin = DateTime.UtcNow;
            originFrame = PcmBuffer.NowFrame();
            pump = new Thread(Pump) { IsBackground = true, Name = "audio-pump", Priority = ThreadPriority.AboveNormal };
            pump.Start();
            return origin;
        }

        public string Describe()
        {
            return "albion " + game.Status + ", discord " + discord.Status + ", ts " + ts.Status + ", mic " + mic.Status;
        }

        void Pump()
        {
            long written = originFrame;
            while (!stop)
            {
                // Allow 120 ms for device packets to arrive. Their sample timestamps remain unchanged.
                long due = PcmBuffer.NowFrame() - 5760 - Math.Max(0, Math.Max(systemAdvanceFrames, gameAdvanceFrames)) - written;
                if (due < PipeOut.BlockFrames) { Thread.Sleep(10); continue; }
                // Catch up in timestamp order after a scheduler stall. The two-second sample
                // history supplies recent audio; any older missing samples are emitted as silence.
                // Beyond the pipe queue's 90-second capacity, resume at the live position.
                if (due > 90L * 48000) written += due - PipeOut.BlockFrames;
                const int bytes = PipeOut.BlockFrames * 4;
                var bSys = Pipes[0].RentBlock(); var bGame = Pipes[1].RentBlock();
                var bDis = Pipes[2].RentBlock(); var bTs = Pipes[3].RentBlock(); var bMic = Pipes[4].RentBlock();
                sys.Buffer.Read(bSys, written + systemAdvanceFrames);
                game.Buffer.Read(bGame, written + gameAdvanceFrames);
                discord.Buffer.Read(bDis, written);
                ts.Buffer.Read(bTs, written); mic.Buffer.Read(bMic, written);
                if (micInMix)
                {
                    for (int i = 0; i < bytes; i += 2)
                    {
                        int s = (short)(bSys[i] | bSys[i + 1] << 8) + (short)(bMic[i] | bMic[i + 1] << 8);
                        if (s > 32767) s = 32767; else if (s < -32768) s = -32768;
                        bSys[i] = (byte)s; bSys[i + 1] = (byte)(s >> 8);
                    }
                }
                if (vad) { Detect(0, bDis, bytes); Detect(1, bTs, bytes); Detect(2, bMic, bytes); }
                Pipes[0].Push(bSys); Pipes[1].Push(bGame); Pipes[2].Push(bDis); Pipes[3].Push(bTs); Pipes[4].Push(bMic);
                written += PipeOut.BlockFrames;
            }
        }

        /// Level-based voice activity: RMS over 10 ms frames above about -42 dBFS, held for 400 ms.
        void Detect(int k, byte[] b, int bytes)
        {
            long now = Environment.TickCount;
            bool loud = false;
            for (int off = 0; off + 1920 <= bytes && !loud; off += 1920)
            {
                double sum = 0;
                for (int i = off; i < off + 1920; i += 4) { int v = (short)(b[i] | b[i + 1] << 8); sum += (double)v * v; }
                if (sum / 480 > 260 * 260) loud = true;
            }
            lock (talk)
            {
                if (loud)
                {
                    lastLoud[k] = now;
                    if (open[k] == null) { open[k] = new Talk { Start = DateTime.UtcNow, Who = Talkers[k] }; }
                }
                else if (open[k] != null && now - lastLoud[k] > 400)
                {
                    open[k].End = DateTime.UtcNow.AddMilliseconds(-400);
                    if ((open[k].End - open[k].Start).TotalMilliseconds >= 250) talk.Add(open[k]);
                    open[k] = null;
                }
            }
        }

        public void ResetTalk() { lock (talk) { talk.Clear(); for (int i = 0; i < 3; i++) open[i] = null; } }

        public List<Talk> TalkSpans()
        {
            lock (talk)
            {
                var r = new List<Talk>(talk);
                foreach (var o in open) if (o != null) r.Add(new Talk { Start = o.Start, End = DateTime.UtcNow, Who = o.Who });
                return r;
            }
        }

        public void Stop()
        {
            stop = true;
            if (pump != null) pump.Join(1000);
            sys.Stop(); game.Stop(); discord.Stop(); ts.Stop(); mic.Stop();
            foreach (var p in Pipes) p.Close();
        }
    }
}
