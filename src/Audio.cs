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
        void EnumAudioEndpoints(int dataFlow, int stateMask, out IMMDeviceCollection devices);
        IMMDevice GetDefaultAudioEndpoint(int dataFlow, int role);
        IMMDevice GetDevice([MarshalAs(UnmanagedType.LPWStr)] string id);
    }

    [ComImport, Guid("0BD7A1BE-7A1A-44DB-8397-CC5392387B5E"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IMMDeviceCollection
    {
        void GetCount(out uint count);
        void Item(uint index, out IMMDevice device);
    }

    [StructLayout(LayoutKind.Sequential)]
    struct PROPERTYKEY { public Guid fmtid; public uint pid; }

    [StructLayout(LayoutKind.Sequential)]
    struct PROPVARIANT { public short vt, r1, r2, r3; public IntPtr p, p2; }

    [ComImport, Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IPropertyStore
    {
        void GetCount(out uint count);
        void GetAt(uint index, out PROPERTYKEY key);
        void GetValue(ref PROPERTYKEY key, out PROPVARIANT value);
    }

    [ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")]
    class MMDeviceEnumeratorCo { }

    [ComImport, Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IMMDevice
    {
        [return: MarshalAs(UnmanagedType.IUnknown)]
        object Activate(ref Guid iid, int clsCtx, IntPtr activationParams);
        void OpenPropertyStore(int access, out IPropertyStore store);
        void GetId([MarshalAs(UnmanagedType.LPWStr)] out string id);
        [PreserveSig] int GetState(out uint state);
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

    [StructLayout(LayoutKind.Sequential)]
    struct AudioClientProperties
    {
        public uint cbSize;
        public int bIsOffload;
        public int eCategory;
        public int Options;
    }

    [ComImport, Guid("726778CD-F60A-4eda-82DE-E47610CD78AA"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAudioClient2
    {
        // IAudioClient methods (vtable slots 0..11)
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
        [return: MarshalAs(UnmanagedType.IUnknown)] object GetService(ref Guid iid);
        // IAudioClient2 methods
        [PreserveSig] int IsOffloadCapable(int category, out int pbOffloadCapable);
        [PreserveSig] int SetClientProperties(ref AudioClientProperties pProperties);
        [PreserveSig] int GetBufferSizeLimits(IntPtr pFormat, int bEventDriven, out long phnsMinBufferDuration, out long phnsMaxBufferDuration);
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
    class ActivationHandler : IActivateAudioInterfaceCompletionHandler, IAgileObject, IDisposable
    {
        public readonly ManualResetEvent Done = new ManualResetEvent(false);
        public void ActivateCompleted(IActivateAudioInterfaceAsyncOperation op) { try { Done.Set(); } catch (ObjectDisposedException) { } }
        public void Dispose() { Done.Dispose(); }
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
            int offset = (int)(((frame % Capacity) + Capacity) % Capacity) * Bpf;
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

        void StoreBytes(long frame, int count, byte[] data, int srcByteOffset, bool silence)
        {
            int offset = (int)(((frame % Capacity) + Capacity) % Capacity) * Bpf;
            int bytes = count * Bpf;
            int first = Math.Min(bytes, ring.Length - offset);
            if (silence || data == null)
            {
                Array.Clear(ring, offset, first);
                Array.Clear(ring, 0, bytes - first);
            }
            else
            {
                Buffer.BlockCopy(data, srcByteOffset, ring, offset, first);
                if (bytes > first) Buffer.BlockCopy(data, srcByteOffset + first, ring, 0, bytes - first);
            }
        }

        // Tolerance for continuous WASAPI QPC packet jitter (USB 1 ms framing, Bluetooth A2DP/HFP batching, Sonar/SRC buffering).
        // Appending contiguously within +/-80 ms prevents micro-gaps and sample drops that cause audible static/crackling.
        const int JitterToleranceFrames = Rate * 80 / 1000; // 3840 frames = 80 ms

        long ResolveStart(long now, int frames, int flags, long qpc100ns)
        {
            bool discont = (flags & 1) != 0;   // AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY
            bool silent = (flags & 2) != 0;    // AUDCLNT_BUFFERFLAGS_SILENT
            bool badTs = (flags & 4) != 0;     // AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR
            long start = (long)Math.Round(qpc100ns * (Rate / 10000000.0));
            if (badTs || start <= 0 || Math.Abs(now - start) > Capacity)
                start = end != 0 && Math.Abs(now - end) < Rate / 5 ? end : now - frames;
            if (end != 0 && !discont)
            {
                long delta = start - end;
                if (Math.Abs(delta) <= JitterToleranceFrames)
                {
                    // Gently re-sync slow crystal clock drift only on silent packets (inaudible);
                    // during active audio, stay strictly contiguous so zero samples are dropped or zero-filled.
                    if (!silent || Math.Abs(delta) <= 48) start = end;
                }
            }
            return start;
        }

        public void Write(IntPtr data, int frames, int flags, long qpc100ns)
        {
            if (frames <= 0) return;
            long now = NowFrame();
            lock (lk)
            {
                long start = ResolveStart(now, frames, flags, qpc100ns);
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

        public void WritePcm(byte[] data, int frames, int flags, long qpc100ns)
        {
            if (frames <= 0) return;
            long now = NowFrame();
            int srcOff = 0;
            lock (lk)
            {
                long start = ResolveStart(now, frames, flags, qpc100ns);
                if (frames > Capacity)
                {
                    int skip = frames - Capacity;
                    srcOff = skip * Bpf;
                    start += skip;
                    frames = Capacity;
                }
                if (end == 0 || start >= end + Capacity) oldest = end = start;
                if (start > end) StoreBytes(end, (int)(start - end), null, 0, true);
                int overlap = (int)Math.Min(frames, Math.Max(0, end - start));
                if (overlap == frames) return;
                StoreBytes(start + overlap, frames - overlap, data, srcOff + overlap * Bpf, (flags & 2) != 0);
                end = start + frames;
                oldest = Math.Max(oldest, end - Capacity);
            }
        }

        /// The caller supplies a zeroed block; missing or silent devices stay silent.
        /// Returns true if any samples were copied into dst.
        public bool Read(byte[] dst, long start)
        {
            lock (lk)
            {
                long from = Math.Max(start, oldest), to = Math.Min(start + dst.Length / Bpf, end);
                if (to <= from) return false;
                int bytes = (int)(to - from) * Bpf, offset = (int)(((from % Capacity) + Capacity) % Capacity) * Bpf;
                int dstOffset = (int)(from - start) * Bpf, first = Math.Min(bytes, ring.Length - offset);
                Buffer.BlockCopy(ring, offset, dst, dstOffset, first);
                if (bytes > first) Buffer.BlockCopy(ring, 0, dst, dstOffset + first, bytes - first);
                return true;
            }
        }

        public void Clear() { lock (lk) { oldest = end = 0; } }
    }

    /// Converts native WASAPI mix-format packets (f32 / s16 / s24 / s32, 1..8+ channels, any sample rate)
    /// into clean 48 kHz stereo s16le without relying on Windows AUTOCONVERTPCM on loopback/mic endpoints.
    class PcmConverter
    {
        static readonly Guid SubtypePcm = new Guid("00000001-0000-0010-8000-00aa00389b71");
        static readonly Guid SubtypeFloat = new Guid("00000003-0000-0010-8000-00aa00389b71");

        public readonly int SampleRate;
        public readonly int Channels;
        public readonly int Bits;
        public readonly int BlockAlign;
        public readonly bool IsFloat;
        public readonly bool Native;
        public readonly uint ChannelMask;
        readonly bool dcBlock;
        readonly float[] chanGainL, chanGainR;

        // Reusable packet scratch buffers (zero GC allocations during steady-state capture)
        byte[] rawBuf = new byte[0];
        float[] stBuf = new float[0];
        byte[] outBuf = new byte[0];

        // Continuous resampler state across packet boundaries
        double phase;
        float prevL, prevR;
        bool hasPrev;

        // First-order DC-offset blocker state (~80 Hz cutoff at 48 kHz; eliminates analog mic DC bias/hum)
        float dcInL, dcOutL, dcInR, dcOutR;

        // Auto-center detector for 2-channel XLR audio interfaces (Focusrite Scarlett, Behringer, Audient, GoXLR)
        // where a single mic plugged into Input 1 (L) or Input 2 (R) leaves the other channel dead silent.
        double micEnvL, micEnvR;
        int micCenterMode; // 0 = stereo, 1 = L-only -> mono, 2 = R-only -> mono
        int micCenterCount;

        public PcmConverter(int sampleRate, int channels, int bits, int blockAlign, bool isFloat, bool native, bool dcBlock)
            : this(sampleRate, channels, bits, blockAlign, isFloat, native, dcBlock, 0) { }

        public PcmConverter(int sampleRate, int channels, int bits, int blockAlign, bool isFloat, bool native, bool dcBlock, uint channelMask)
        {
            SampleRate = sampleRate;
            Channels = channels;
            Bits = bits;
            BlockAlign = blockAlign;
            IsFloat = isFloat;
            Native = native;
            ChannelMask = channelMask;
            this.dcBlock = dcBlock;
            if (channels > 2) BuildDownmixMatrix(channels, channelMask, out chanGainL, out chanGainR);
        }

        /// Builds an exact stereo downmix matrix from WAVEFORMATEXTENSIBLE dwChannelMask (supports 2.1, Quad, 5.1,
        /// 5.1 Side, 7.1, and 7.1.4 Dolby Atmos / Windows Sonic spatial audio), with safe fallback when mask == 0.
        static void BuildDownmixMatrix(int ch, uint mask, out float[] gL, out float[] gR)
        {
            gL = new float[ch];
            gR = new float[ch];
            var bits = new List<uint>();
            if (mask != 0)
            {
                for (int b = 0; b < 32 && bits.Count < ch; b++)
                    if ((mask & (1u << b)) != 0) bits.Add(1u << b);
            }
            if (bits.Count == ch)
            {
                float sumL = 0f, sumR = 0f;
                for (int i = 0; i < ch; i++)
                {
                    uint sp = bits[i];
                    float wl = 0f, wr = 0f;
                    switch (sp)
                    {
                        case 0x0001: wl = 1.0f; break;                                   // FL
                        case 0x0002: wr = 1.0f; break;                                   // FR
                        case 0x0004: wl = 0.7071f; wr = 0.7071f; break;                  // FC
                        case 0x0008: break;                                              // LFE (omit from stereo mix to avoid mud/clipping)
                        case 0x0010: wl = 0.7071f; break;                                // BL
                        case 0x0020: wr = 0.7071f; break;                                // BR
                        case 0x0040: wl = 0.85f; wr = 0.35f; break;                      // FLC
                        case 0x0080: wl = 0.35f; wr = 0.85f; break;                      // FRC
                        case 0x0100: wl = 0.5f; wr = 0.5f; break;                        // BC
                        case 0x0200: wl = 0.7071f; break;                                // SL
                        case 0x0400: wr = 0.7071f; break;                                // SR
                        case 0x0800: wl = 0.4f; wr = 0.4f; break;                        // TC
                        case 0x1000: wl = 0.5f; break;                                   // TFL
                        case 0x2000: wl = 0.35f; wr = 0.35f; break;                      // TFC
                        case 0x4000: wr = 0.5f; break;                                   // TFR
                        case 0x8000: wl = 0.5f; break;                                   // TBL
                        case 0x10000: wl = 0.35f; wr = 0.35f; break;                     // TBC
                        case 0x20000: wr = 0.5f; break;                                  // TBR
                        default: if ((i & 1) == 0) wl = 0.5f; else wr = 0.5f; break;
                    }
                    gL[i] = wl; gR[i] = wr;
                    sumL += wl; sumR += wr;
                }
                float norm = Math.Max(1f, Math.Max(sumL, sumR) * 0.62f);
                for (int i = 0; i < ch; i++) { gL[i] /= norm; gR[i] /= norm; }
                return;
            }
            // Fallback when dwChannelMask is 0 or doesn't match channel count: standard Windows order
            if (ch == 4)
            {
                gL[0] = 0.85f; gR[1] = 0.85f; gL[2] = 0.601f; gR[3] = 0.601f;
            }
            else if (ch == 6)
            {
                gL[0] = 0.80f; gR[1] = 0.80f; gL[2] = 0.566f; gR[2] = 0.566f; gL[4] = 0.566f; gR[5] = 0.566f;
            }
            else if (ch >= 8)
            {
                gL[0] = 0.72f; gR[1] = 0.72f; gL[2] = 0.509f; gR[2] = 0.509f; gL[4] = 0.509f; gR[5] = 0.509f; gL[6] = 0.509f; gR[7] = 0.509f;
            }
            else
            {
                int nL = (ch + 1) / 2, nR = ch / 2;
                for (int i = 0; i < ch; i++) { if ((i & 1) == 0) gL[i] = 1f / Math.Max(1, nL); else gR[i] = 1f / Math.Max(1, nR); }
            }
        }

        public bool IsDirectS16Stereo48k { get { return !IsFloat && Bits == 16 && Channels == 2 && SampleRate == 48000 && !dcBlock; } }

        public string Describe()
        {
            return SampleRate + "Hz " + Channels + "ch " + (IsFloat ? "f" : "s") + Bits + (Native ? " native" : " autoconv");
        }

        public static PcmConverter TryParse(IntPtr wfex, bool native, bool dcBlock)
        {
            if (wfex == IntPtr.Zero) return null;
            ushort tag = (ushort)Marshal.ReadInt16(wfex, 0);
            ushort ch = (ushort)Marshal.ReadInt16(wfex, 2);
            int rate = Marshal.ReadInt32(wfex, 4);
            ushort align = (ushort)Marshal.ReadInt16(wfex, 12);
            ushort bits = (ushort)Marshal.ReadInt16(wfex, 14);
            ushort cbSize = (ushort)Marshal.ReadInt16(wfex, 16);
            uint mask = 0;
            bool isFloat = false;
            if (tag == 3) isFloat = true;
            else if (tag == 1) isFloat = false;
            else if (tag == 0xFFFE && cbSize >= 22)
            {
                mask = (uint)Marshal.ReadInt32(wfex, 20);
                byte[] gb = new byte[16];
                Marshal.Copy(IntPtr.Add(wfex, 24), gb, 0, 16);
                var sub = new Guid(gb);
                if (sub == SubtypeFloat) isFloat = true;
                else if (sub == SubtypePcm) isFloat = false;
                else return null;
            }
            else return null;

            if (ch < 1 || ch > 16 || rate < 8000 || rate > 384000) return null;
            if (isFloat && bits != 32) return null;
            if (!isFloat && bits != 16 && bits != 24 && bits != 32) return null;
            if (align < ch * (bits / 8)) return null;
            return new PcmConverter(rate, ch, bits, align, isFloat, native, dcBlock, mask);
        }

        public void Reset()
        {
            phase = 0; prevL = prevR = 0; hasPrev = false;
            dcInL = dcOutL = dcInR = dcOutR = 0;
            micEnvL = micEnvR = 0; micCenterMode = 0; micCenterCount = 0;
        }

        static float Clamp(float v)
        {
            if (float.IsNaN(v) || float.IsInfinity(v)) return 0f;
            if (v > 1f) return 1f;
            if (v < -1f) return -1f;
            return v;
        }

        static short FloatToS16(float v)
        {
            v = Clamp(v);
            int s = (int)Math.Round(v * 32767f);
            if (s > 32767) return 32767;
            if (s < -32768) return -32768;
            return (short)s;
        }

        float ReadSample(byte[] b, int off)
        {
            if (IsFloat)
            {
                float f = BitConverter.ToSingle(b, off);
                return float.IsNaN(f) || float.IsInfinity(f) ? 0f : f;
            }
            if (Bits == 16)
            {
                short s = (short)(b[off] | (b[off + 1] << 8));
                return s / 32768f;
            }
            if (Bits == 24)
            {
                int s = (b[off] << 8) | (b[off + 1] << 16) | (b[off + 2] << 24);
                return (s >> 8) / 8388608f;
            }
            int s32 = b[off] | (b[off + 1] << 8) | (b[off + 2] << 16) | (b[off + 3] << 24);
            return s32 / 2147483648f;
        }

        void DownmixFrame(byte[] b, int frameOff, out float l, out float r)
        {
            int bps = Bits >> 3;
            if (Channels == 1)
            {
                l = r = ReadSample(b, frameOff);
                return;
            }
            if (Channels == 2)
            {
                l = ReadSample(b, frameOff);
                r = ReadSample(b, frameOff + bps);
                if (dcBlock)
                {
                    // Auto-center single-input 2ch XLR interfaces (Focusrite Scarlett, Behringer, Audient, GoXLR)
                    // where the mic feeds only L or only R while the unused channel is dead silent.
                    float al = l < 0f ? -l : l, ar = r < 0f ? -r : r;
                    micEnvL = micEnvL * 0.999 + al * 0.001;
                    micEnvR = micEnvR * 0.999 + ar * 0.001;
                    if (++micCenterCount >= 4096)
                    {
                        micCenterCount = 0;
                        if (micEnvL > 0.004 && micEnvR < micEnvL * 0.08) micCenterMode = 1;
                        else if (micEnvR > 0.004 && micEnvL < micEnvR * 0.08) micCenterMode = 2;
                        else if (micEnvL > 0.002 && micEnvR > 0.002) micCenterMode = 0;
                    }
                    if (micCenterMode == 1) r = l;
                    else if (micCenterMode == 2) l = r;
                }
                return;
            }
            float sumL = 0f, sumR = 0f;
            for (int c = 0; c < Channels; c++)
            {
                float gl = chanGainL[c], gr = chanGainR[c];
                if (gl == 0f && gr == 0f) continue;
                float v = ReadSample(b, frameOff + c * bps);
                sumL += v * gl;
                sumR += v * gr;
            }
            l = sumL;
            r = sumR;
        }

        void ApplyDcBlock(ref float l, ref float r)
        {
            if (!dcBlock) return;
            // ~80 Hz 1st-order high-pass at 48 kHz: removes analog mic DC bias, 50/60 Hz hum, and PC fan rumble
            // without touching human voice fundamentals (~85+ Hz).
            const float R = 0.9896f;
            float yl = l - dcInL + R * dcOutL;
            dcInL = l; dcOutL = yl; l = yl;
            float yr = r - dcInR + R * dcOutR;
            dcInR = r; dcOutR = yr; r = yr;
        }

        /// Converts a WASAPI packet into 48 kHz stereo s16le. Returns the reused output byte buffer and outFrames.
        public byte[] Convert(IntPtr data, int inFrames, bool silent, out int outFrames)
        {
            if (inFrames <= 0) { outFrames = 0; return outBuf; }
            if (silent)
            {
                if (SampleRate == 48000) outFrames = inFrames;
                else
                {
                    double step = SampleRate / 48000.0;
                    int cnt = 0;
                    while (phase < inFrames - 1) { phase += step; cnt++; }
                    phase -= inFrames;
                    outFrames = cnt;
                }
                prevL = prevR = 0f; hasPrev = false;
                return null;
            }
            int rawBytes = inFrames * BlockAlign;
            if (rawBuf.Length < rawBytes) rawBuf = new byte[rawBytes];
            Marshal.Copy(data, rawBuf, 0, rawBytes);
            return ConvertBytes(rawBuf, inFrames, out outFrames);
        }

        /// Managed-array overload (also used by unit tests).
        public byte[] ConvertBytes(byte[] src, int inFrames, out int outFrames)
        {
            if (inFrames <= 0) { outFrames = 0; return outBuf; }
            if (SampleRate == 48000)
            {
                int need = inFrames * 4;
                if (outBuf.Length < need) outBuf = new byte[need];
                for (int i = 0; i < inFrames; i++)
                {
                    float l, r;
                    DownmixFrame(src, i * BlockAlign, out l, out r);
                    ApplyDcBlock(ref l, ref r);
                    short sl = FloatToS16(l), sr = FloatToS16(r);
                    int o = i * 4;
                    outBuf[o] = (byte)sl; outBuf[o + 1] = (byte)(sl >> 8);
                    outBuf[o + 2] = (byte)sr; outBuf[o + 3] = (byte)(sr >> 8);
                }
                outFrames = inFrames;
                return outBuf;
            }

            // Downmix input frames to stereo float first
            int stLen = inFrames * 2;
            if (stBuf.Length < stLen) stBuf = new float[stLen];
            for (int i = 0; i < inFrames; i++)
            {
                float l, r;
                DownmixFrame(src, i * BlockAlign, out l, out r);
                stBuf[i * 2] = l;
                stBuf[i * 2 + 1] = r;
            }

            double step = SampleRate / 48000.0;
            int maxOut = (int)Math.Ceiling(inFrames / step) + 4;
            if (outBuf.Length < maxOut * 4) outBuf = new byte[maxOut * 4];
            int produced = 0;
            if (!hasPrev) { prevL = stBuf[0]; prevR = stBuf[1]; hasPrev = true; }

            if (step > 1.05)
            {
                // Downsampling (e.g., 96 kHz / 192 kHz -> 48 kHz): windowed average across [phase - half, phase + half]
                // to prevent high-frequency aliasing static/hiss.
                double half = step * 0.5;
                while (phase < inFrames - 1)
                {
                    int a = Math.Max(-1, (int)Math.Floor(phase - half));
                    int b = Math.Min(inFrames - 1, (int)Math.Ceiling(phase + half));
                    float sumL = 0f, sumR = 0f, wSum = 0f;
                    for (int idx = a; idx <= b; idx++)
                    {
                        float dist = (float)Math.Abs(idx - phase);
                        float w = Math.Max(0.001f, 1f - dist / (float)(half + 0.5));
                        float fl = idx < 0 ? prevL : stBuf[idx * 2];
                        float fr = idx < 0 ? prevR : stBuf[idx * 2 + 1];
                        sumL += fl * w; sumR += fr * w; wSum += w;
                    }
                    float l = wSum > 0f ? sumL / wSum : 0f;
                    float r = wSum > 0f ? sumR / wSum : 0f;
                    ApplyDcBlock(ref l, ref r);
                    short sl = FloatToS16(l), sr = FloatToS16(r);
                    int o = produced * 4;
                    outBuf[o] = (byte)sl; outBuf[o + 1] = (byte)(sl >> 8);
                    outBuf[o + 2] = (byte)sr; outBuf[o + 3] = (byte)(sr >> 8);
                    produced++;
                    phase += step;
                }
            }
            else
            {
                // Upsampling / near-unity (e.g., 44.1 kHz / 16 kHz -> 48 kHz): continuous linear interpolation
                // across packet boundaries (phase carries smoothly from -1..0 into the next packet).
                while (phase < inFrames - 1)
                {
                    int i0 = (int)Math.Floor(phase);
                    float frac = (float)(phase - i0);
                    int i1 = Math.Max(0, Math.Min(inFrames - 1, i0 + 1));
                    float l0 = i0 < 0 ? prevL : stBuf[i0 * 2];
                    float r0 = i0 < 0 ? prevR : stBuf[i0 * 2 + 1];
                    float l1 = stBuf[i1 * 2];
                    float r1 = stBuf[i1 * 2 + 1];
                    float l = l0 + (l1 - l0) * frac;
                    float r = r0 + (r1 - r0) * frac;
                    ApplyDcBlock(ref l, ref r);
                    short sl = FloatToS16(l), sr = FloatToS16(r);
                    int o = produced * 4;
                    outBuf[o] = (byte)sl; outBuf[o + 1] = (byte)(sl >> 8);
                    outBuf[o + 2] = (byte)sr; outBuf[o + 3] = (byte)(sr >> 8);
                    produced++;
                    phase += step;
                }
            }
            phase -= inFrames;
            prevL = stBuf[(inFrames - 1) * 2];
            prevR = stBuf[(inFrames - 1) * 2 + 1];
            outFrames = produced;
            return outBuf;
        }
    }
    enum SourceKind { SystemLoopback, Process, Microphone }

    class CaptureSource
    {
        public readonly string Name;
        public readonly PcmBuffer Buffer = new PcmBuffer();
        readonly SourceKind kind;
        readonly Func<int> findPid;
        readonly string preferredDeviceId;
        Thread thread;
        volatile bool stop;
        public volatile string Status = "idle";

        static Guid IID_IAudioClient = new Guid("1CB9AD4C-DBFA-4c32-B178-C2F568A703B2");
        static Guid IID_IAudioCaptureClient = new Guid("C8ADBD64-E71E-48a0-A4DE-185C395CD317");
        static PROPERTYKEY PKEY_Device_FriendlyName = new PROPERTYKEY { fmtid = new Guid("A45C254E-DF1C-4EFD-8020-67D146A850E0"), pid = 14 };

        const int AUDCLNT_STREAMFLAGS_LOOPBACK = 0x00020000;
        const int AUDCLNT_STREAMFLAGS_EVENTCALLBACK = 0x00040000;
        const int AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM = unchecked((int)0x80000000);
        const int AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY = 0x08000000;

        [DllImport("Mmdevapi.dll", ExactSpelling = true, PreserveSig = false)]
        static extern void ActivateAudioInterfaceAsync([MarshalAs(UnmanagedType.LPWStr)] string path,
            [MarshalAs(UnmanagedType.LPStruct)] Guid riid, IntPtr activationParams,
            IActivateAudioInterfaceCompletionHandler handler, out IActivateAudioInterfaceAsyncOperation op);
        [DllImport("ole32.dll")] static extern int PropVariantClear(ref PROPVARIANT pv);

        public CaptureSource(string name, SourceKind kind, Func<int> findPid) : this(name, kind, findPid, null) { }

        public CaptureSource(string name, SourceKind kind, Func<int> findPid, string preferredDeviceId)
        {
            Name = name; this.kind = kind; this.findPid = findPid;
            this.preferredDeviceId = string.IsNullOrEmpty(preferredDeviceId) ? null : preferredDeviceId;
        }

        /// Active Windows audio endpoints: dataFlow 0 = speakers/headset (render), 1 = microphone (capture).
        public static List<KeyValuePair<string, string>> ListDevices(int dataFlow)
        {
            var list = new List<KeyValuePair<string, string>>();
            IMMDeviceEnumerator en = null; IMMDeviceCollection col = null;
            try
            {
                en = (IMMDeviceEnumerator)new MMDeviceEnumeratorCo();
                en.EnumAudioEndpoints(dataFlow, 1 /* DEVICE_STATE_ACTIVE */, out col);
                uint count; col.GetCount(out count);
                for (uint i = 0; i < count; i++)
                {
                    IMMDevice dev = null; IPropertyStore ps = null;
                    try
                    {
                        col.Item(i, out dev);
                        string id; dev.GetId(out id);
                        dev.OpenPropertyStore(0 /* STGM_READ */, out ps);
                        var key = PKEY_Device_FriendlyName;
                        PROPVARIANT pv;
                        ps.GetValue(ref key, out pv);
                        string name = pv.vt == 31 && pv.p != IntPtr.Zero ? Marshal.PtrToStringUni(pv.p) : id;
                        PropVariantClear(ref pv);
                        if (!string.IsNullOrEmpty(id)) list.Add(new KeyValuePair<string, string>(id, name ?? id));
                    }
                    catch { }
                    finally
                    {
                        if (ps != null) Marshal.ReleaseComObject(ps);
                        if (dev != null) Marshal.ReleaseComObject(dev);
                    }
                }
            }
            catch { }
            finally
            {
                if (col != null) Marshal.ReleaseComObject(col);
                if (en != null) Marshal.ReleaseComObject(en);
            }
            return list;
        }

        public void Start()
        {
            stop = false;
            thread = new Thread(Run) { IsBackground = true, Name = "cap-" + Name, Priority = ThreadPriority.AboveNormal };
            thread.SetApartmentState(ApartmentState.MTA);
            thread.Start();
        }

        public void RequestStop() { stop = true; }
        public void JoinStop() { if (thread != null) thread.Join(2000); }
        public void Stop() { RequestStop(); JoinStop(); }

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

        static IntPtr MakeFloatFormat()
        {
            IntPtr p = Marshal.AllocCoTaskMem(18);
            Marshal.WriteInt16(p, 0, 3);       // WAVE_FORMAT_IEEE_FLOAT
            Marshal.WriteInt16(p, 2, 2);       // channels
            Marshal.WriteInt32(p, 4, 48000);   // rate
            Marshal.WriteInt32(p, 8, 384000);  // bytes/s
            Marshal.WriteInt16(p, 12, 8);      // block align
            Marshal.WriteInt16(p, 14, 32);     // bits
            Marshal.WriteInt16(p, 16, 0);
            return p;
        }

        /// The current default device's id, so a switch (headset plugged in, speakers chosen) is followed.
        internal static string DefaultId(int dataFlow) { return ResolvedDeviceId(dataFlow, null); }

        internal static string ResolvedDeviceId(int dataFlow, string preferredId)
        {
            return ResolvedDeviceId(dataFlow, preferredId, null);
        }

        internal static string ResolvedDeviceId(int dataFlow, string preferredId, IMMDeviceEnumerator sharedEn)
        {
            IMMDeviceEnumerator en = sharedEn;
            bool ownEn = false;
            try
            {
                if (en == null) { en = (IMMDeviceEnumerator)new MMDeviceEnumeratorCo(); ownEn = true; }
                if (!string.IsNullOrEmpty(preferredId))
                {
                    IMMDevice pref = null;
                    try
                    {
                        pref = en.GetDevice(preferredId);
                        uint state;
                        if (pref != null && pref.GetState(out state) == 0 && state == 1 /* DEVICE_STATE_ACTIVE */)
                        {
                            string pid; pref.GetId(out pid);
                            return pid;
                        }
                    }
                    catch { }
                    finally { if (pref != null) Marshal.ReleaseComObject(pref); }
                }
                // Try eConsole (0) first, then eCommunications (2) and eMultimedia (1) so headsets whose mic/chat
                // endpoint is only assigned as Default Communications Device (Sonar, Astro, Bluetooth) still resolve.
                foreach (int role in new[] { 0, 2, 1 })
                {
                    IMMDevice dev = null;
                    try
                    {
                        dev = en.GetDefaultAudioEndpoint(dataFlow, role);
                        if (dev != null)
                        {
                            string id; dev.GetId(out id);
                            if (!string.IsNullOrEmpty(id)) return id;
                        }
                    }
                    catch { }
                    finally { if (dev != null) Marshal.ReleaseComObject(dev); }
                }
                return null;
            }
            catch { return null; } // no device at all right now
            finally { if (ownEn && en != null) Marshal.ReleaseComObject(en); }
        }

        internal static string DeviceName(int dataFlow, string deviceId)
        {
            string id = ResolvedDeviceId(dataFlow, deviceId);
            if (string.IsNullOrEmpty(id)) return null;
            foreach (var d in ListDevices(dataFlow))
                if (string.Equals(d.Key, id, StringComparison.OrdinalIgnoreCase)) return d.Value;
            return null;
        }

        static IAudioClient ActivateDevice(int dataFlow, string deviceId, IMMDeviceEnumerator sharedEn)
        {
            IMMDeviceEnumerator en = sharedEn;
            bool ownEn = false;
            IMMDevice dev = null;
            try
            {
                if (en == null) { en = (IMMDeviceEnumerator)new MMDeviceEnumeratorCo(); ownEn = true; }
                dev = !string.IsNullOrEmpty(deviceId) ? en.GetDevice(deviceId) : en.GetDefaultAudioEndpoint(dataFlow, 0);
                Guid iid = IID_IAudioClient;
                object o = dev.Activate(ref iid, 23, IntPtr.Zero);
                return (IAudioClient)o;
            }
            finally
            {
                if (dev != null) Marshal.ReleaseComObject(dev);
                if (ownEn && en != null) Marshal.ReleaseComObject(en);
            }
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
            IActivateAudioInterfaceAsyncOperation op = null;
            try
            {
                using (var h = new ActivationHandler())
                {
                    ActivateAudioInterfaceAsync("VAD\\Process_Loopback", IID_IAudioClient, prop, h, out op);
                    if (!h.Done.WaitOne(5000)) throw new TimeoutException("process loopback activation timed out");
                    int hr; object o;
                    op.GetActivateResult(out hr, out o);
                    if (hr < 0) Marshal.ThrowExceptionForHR(hr);
                    return (IAudioClient)o;
                }
            }
            finally
            {
                if (op != null) Marshal.ReleaseComObject(op);
                Marshal.FreeHGlobal(prop); Marshal.FreeHGlobal(prm);
            }
        }

        void Run()
        {
            string lastErr = null;
            IMMDeviceEnumerator threadEn = null;
            try
            {
                if (kind != SourceKind.Process)
                    try { threadEn = (IMMDeviceEnumerator)new MMDeviceEnumeratorCo(); } catch { }
                while (!stop)
                {
                    int pid = 0; string devId = null;
                    IAudioClient ac = null; IAudioCaptureClient cc = null; IntPtr fmt = IntPtr.Zero;
                    int retryDelayMs = 0;
                    try
                    {
                        PcmConverter conv = null;
                        bool eventDriven = true;
                        if (kind == SourceKind.Process)
                        {
                            pid = findPid();
                            if (pid == 0) { Status = "not running"; Buffer.Clear(); Sleep(2000); continue; }
                            ac = ActivateProcess(pid);
                            int pFlags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
                            // Prefer 32-bit float with high-quality SRC to avoid premature quantization/aliasing; fall back to s16le on a fresh IAudioClient if rejected.
                            fmt = MakeFloatFormat();
                            try
                            {
                                ac.Initialize(0, pFlags, 2000000, 0, fmt, IntPtr.Zero);
                                conv = new PcmConverter(48000, 2, 32, 8, true, false, false);
                            }
                            catch
                            {
                                Marshal.ReleaseComObject(ac); ac = ActivateProcess(pid);
                                Marshal.FreeCoTaskMem(fmt); fmt = MakeFormat();
                                ac.Initialize(0, pFlags, 2000000, 0, fmt, IntPtr.Zero);
                                conv = new PcmConverter(48000, 2, 16, 4, false, false, false);
                            }
                        }
                        else if (kind == SourceKind.SystemLoopback)
                        {
                            devId = ResolvedDeviceId(0, preferredDeviceId, threadEn);
                            if (devId == null) { Status = "no device"; Buffer.Clear(); Sleep(5000); continue; }
                            ac = InitEndpoint(0, devId, threadEn, true, false, out fmt, out conv, out eventDriven);
                        }
                        else
                        {
                            devId = ResolvedDeviceId(1, preferredDeviceId, threadEn);
                            if (devId == null) { Status = "no mic"; Buffer.Clear(); Sleep(5000); continue; }
                            ac = InitEndpoint(1, devId, threadEn, false, true, out fmt, out conv, out eventDriven);
                        }

                        using (var ev = eventDriven ? new AutoResetEvent(false) : null)
                        {
                            try
                            {
                                if (ev != null) ac.SetEventHandle(ev.SafeWaitHandle.DangerousGetHandle());
                                Guid iid = IID_IAudioCaptureClient;
                                cc = (IAudioCaptureClient)ac.GetService(ref iid);
                                ac.Start();
                                lastErr = null;
                                Status = (pid != 0 ? "capturing pid " + pid : "capturing") + " (" + conv.Describe() + (eventDriven ? "" : " poll") + ")";
                                Log.Info("audio " + Name + ": " + Status);
                                DateTime nextCheckUtc = DateTime.UtcNow.AddSeconds(2);
                                while (!stop)
                                {
                                    if (ev != null) ev.WaitOne(50);
                                    else Thread.Sleep(10);
                                    int frames, pHr;
                                    while ((pHr = cc.GetNextPacketSize(out frames)) == 0 && frames > 0)
                                    {
                                        IntPtr data; int got, bf; long d1, d2;
                                        int hr = cc.GetBuffer(out data, out got, out bf, out d1, out d2);
                                        if (hr < 0) Marshal.ThrowExceptionForHR(hr);
                                        if (hr != 0 || got == 0) break;
                                        if (conv.IsDirectS16Stereo48k)
                                        {
                                            Buffer.Write(data, got, bf, d2);
                                        }
                                        else
                                        {
                                            int outFrames;
                                            byte[] pcm = conv.Convert(data, got, (bf & 2) != 0, out outFrames);
                                            if (outFrames > 0) Buffer.WritePcm(pcm, outFrames, bf, d2);
                                        }
                                        cc.ReleaseBuffer(got);
                                    }
                                    // Re-initialize immediately on headset replug / format change / audio service restart
                                    // instead of silently recording zeros for the rest of the session.
                                    if (pHr < 0) Marshal.ThrowExceptionForHR(pHr);
                                    if (DateTime.UtcNow >= nextCheckUtc)
                                    {
                                        nextCheckUtc = DateTime.UtcNow.AddSeconds(2);
                                        if (kind == SourceKind.Process) { if (findPid() != pid) break; } // app restarted or closed
                                        else if (ResolvedDeviceId(kind == SourceKind.SystemLoopback ? 0 : 1, preferredDeviceId, threadEn) != devId) { Log.Info("audio " + Name + ": device changed, switching"); break; }
                                    }
                                }
                            }
                            finally
                            {
                                // Always stop & release WASAPI before ev is disposed so Windows never signals a closed/reused handle.
                                try { if (ac != null) ac.Stop(); } catch { }
                                if (cc != null) { Marshal.ReleaseComObject(cc); cc = null; }
                                if (ac != null) { Marshal.ReleaseComObject(ac); ac = null; }
                            }
                        }
                    }
                    catch (COMException ce)
                    {
                        bool oldWindows = IsPre2004Windows();
                        if (kind == SourceKind.Process && (ce.ErrorCode == unchecked((int)0x80004001) || (oldWindows && (ce.ErrorCode == unchecked((int)0x80070057) || ce.ErrorCode == unchecked((int)0x80070490)))))
                        {
                            // Windows 10 builds older than 2004 do not support VAD\Process_Loopback: keep recording cleanly with system mix + mic.
                            Status = "unsupported";
                            Log.Info("audio " + Name + ": per-app audio requires Windows 10 2004+ (" + ce.Message + "), continuing with system mix");
                            return;
                        }
                        if (kind == SourceKind.Process && (ce.ErrorCode == unchecked((int)0x80070057) || ce.ErrorCode == unchecked((int)0x80070490)))
                        {
                            // Transient dead-PID race (e.g. Discord/Albion restarting): clear buffer and retry quickly.
                            Buffer.Clear();
                            retryDelayMs = 500;
                        }
                        else if (ce.ErrorCode == unchecked((int)0x88890004) /* AUDCLNT_E_DEVICE_INVALIDATED */)
                        {
                            Log.Info("audio " + Name + ": device invalidated (replug/format change), reconnecting");
                            Buffer.Clear();
                            retryDelayMs = 250;
                        }
                        else
                        {
                            Status = "error";
                            if (ce.Message != lastErr) { lastErr = ce.Message; Log.Info("audio " + Name + " error: " + ce.Message); }
                            retryDelayMs = 5000;
                        }
                    }
                    catch (Exception e)
                    {
                        Status = "error";
                        if (e.Message != lastErr) { lastErr = e.Message; Log.Info("audio " + Name + " error: " + e.Message); }
                        retryDelayMs = 5000;
                    }
                    finally
                    {
                        if (cc != null) Marshal.ReleaseComObject(cc);
                        if (ac != null) Marshal.ReleaseComObject(ac);
                        if (fmt != IntPtr.Zero) Marshal.FreeCoTaskMem(fmt);
                    }
                    if (retryDelayMs > 0 && !stop) Sleep(retryDelayMs);
                }
            }
            finally
            {
                if (threadEn != null) Marshal.ReleaseComObject(threadEn);
            }
        }

        /// Multi-tier WASAPI endpoint initializer that handles every Windows audio driver quirk cleanly:
        /// 1) Native mix format + event-driven (best quality, zero Windows SRC static on 44.1/96/192kHz & 5.1/7.1/Atmos).
        /// 2) Native mix format + polling mode with default buffer period (fixes virtual drivers like VoiceMeeter/Nahimic/Sonar/BT HFP that reject EVENTCALLBACK or 200 ms buffers).
        /// 3) Windows AUTOCONVERTPCM 48kHz stereo s16le (event-driven, then polling) on a fresh IAudioClient instance.
        static IAudioClient InitEndpoint(int dataFlow, string devId, IMMDeviceEnumerator en, bool loopback, bool isMic, out IntPtr fmt, out PcmConverter conv, out bool eventDriven)
        {
            int baseFlag = loopback ? AUDCLNT_STREAMFLAGS_LOOPBACK : 0;
            Action<IAudioClient> applyMicProps = client =>
            {
                if (!isMic) return;
                // Keep eCategory = AudioCategory_Other (0) without RAW so Bluetooth headsets stay in Hi-Fi A2DP
                // while Realtek/Intel/headset microphone noise-suppression APOs stay active.
                try
                {
                    var ac2 = client as IAudioClient2;
                    if (ac2 != null)
                    {
                        var props = new AudioClientProperties { cbSize = (uint)Marshal.SizeOf(typeof(AudioClientProperties)), bIsOffload = 0, eCategory = 0, Options = 0 };
                        ac2.SetClientProperties(ref props);
                    }
                }
                catch { }
            };

            // Tier 1 & 2: Native mix format (event-driven 200 ms, then polling default buffer)
            foreach (bool useEv in new[] { true, false })
            {
                IAudioClient ac = null; IntPtr f = IntPtr.Zero;
                try
                {
                    ac = ActivateDevice(dataFlow, devId, en);
                    applyMicProps(ac);
                    f = ac.GetMixFormat();
                    var parsed = PcmConverter.TryParse(f, true, isMic);
                    if (parsed != null)
                    {
                        int flags = baseFlag | (useEv ? AUDCLNT_STREAMFLAGS_EVENTCALLBACK : 0);
                        ac.Initialize(0, flags, useEv ? 2000000 : 0, 0, f, IntPtr.Zero);
                        fmt = f; conv = parsed; eventDriven = useEv;
                        return ac;
                    }
                }
                catch { }
                if (f != IntPtr.Zero) Marshal.FreeCoTaskMem(f);
                if (ac != null) Marshal.ReleaseComObject(ac);
            }

            // Tier 3 & 4: AUTOCONVERTPCM 48 kHz stereo s16le on a fresh IAudioClient (event-driven, then polling)
            Exception lastEx = null;
            foreach (bool useEv in new[] { true, false })
            {
                IAudioClient ac = null; IntPtr f = IntPtr.Zero;
                try
                {
                    ac = ActivateDevice(dataFlow, devId, en);
                    applyMicProps(ac);
                    f = MakeFormat();
                    int flags = baseFlag | (useEv ? AUDCLNT_STREAMFLAGS_EVENTCALLBACK : 0) | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
                    ac.Initialize(0, flags, useEv ? 2000000 : 0, 0, f, IntPtr.Zero);
                    fmt = f;
                    conv = new PcmConverter(48000, 2, 16, 4, false, false, isMic);
                    eventDriven = useEv;
                    return ac;
                }
                catch (Exception ex)
                {
                    lastEx = ex;
                    if (f != IntPtr.Zero) Marshal.FreeCoTaskMem(f);
                    if (ac != null) Marshal.ReleaseComObject(ac);
                }
            }
            fmt = IntPtr.Zero; conv = null; eventDriven = false;
            throw lastEx ?? new InvalidOperationException("Could not initialize audio endpoint");
        }

        static bool IsPre2004Windows()
        {
            try
            {
                using (var k = Microsoft.Win32.Registry.LocalMachine.OpenSubKey(@"SOFTWARE\Microsoft\Windows NT\CurrentVersion"))
                {
                    int build;
                    if (k != null && int.TryParse(k.GetValue("CurrentBuildNumber") as string, out build)) return build < 19041;
                }
            }
            catch { }
            return false;
        }

        void Sleep(int ms) { for (int i = 0; i < ms / 50 && !stop; i++) Thread.Sleep(50); }
    }

    /// One ffmpeg input. A thread waits for ffmpeg to connect, then drains a small queue.
    class PipeOut
    {
        public readonly string Path;
        readonly string name;
        readonly NamedPipeServerStream pipe;
        readonly Queue<byte[]> q = new Queue<byte[]>();
        readonly Stack<byte[]> spare = new Stack<byte[]>(4);
        public const int BlockFrames = 960; // 20 ms at 48 kHz (matches AAC frame cadence; halves pipe syscalls & wakeups)
        const int MaxQueueBlocks = 4500;    // 90 s of buffered audio while minimized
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
                if (q.Count >= MaxQueueBlocks) q.Dequeue();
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

    /// Lightweight adaptive soft noise gate for open microphones: learns steady headset/preamp static floor
    /// and smoothly attenuates it by ~34 dB while idle, opening in ~5 ms the instant the player speaks.
    class MicGate
    {
        double floor = 0.006;   // initial ambient floor estimate (~-44 dBFS)
        double gain = 0.02;     // current smooth linear gain (0.02 = -34 dB idle attenuation)
        double winMin = 1.0;
        int winBlocks;
        int holdBlocks;
        const double MinFloor = 0.001;  // -60 dBFS
        const double MaxFloor = 0.045;  // -27 dBFS (covers loud analog headset hiss without eating speech)
        const double IdleGain = 0.02;   // -34 dB soft floor (no abrupt digital silence clicks)
        const int HoldCount = 22;       // 22 * 20 ms = 440 ms hold across natural pauses between words
        const double AttackStep = 1.0 / 240.0;   // ~5 ms attack at 48 kHz
        const double ReleaseStep = 1.0 / 8640.0; // ~180 ms smooth fade-out at 48 kHz

        public void Process(byte[] pcm, int bytes)
        {
            if (pcm == null || bytes < 4) return;
            int frames = bytes >> 2;
            double sum = 0;
            for (int i = 0; i + 1 < bytes; i += 2)
            {
                double s = (short)(pcm[i] | (pcm[i + 1] << 8)) / 32768.0;
                sum += s * s;
            }
            double rms = Math.Sqrt(sum / (frames * 2));

            // Track minimum energy over rolling 0.5 s windows so even loud steady -30 dB analog static
            // is learned quickly while intermittent human speech never pulls the floor up.
            if (rms < winMin) winMin = rms;
            winBlocks++;
            if (winBlocks >= 25) // 25 * 20 ms = 500 ms
            {
                double clamped = Math.Max(MinFloor, Math.Min(MaxFloor, winMin));
                floor = clamped < floor ? floor * 0.55 + clamped * 0.45 : floor * 0.45 + clamped * 0.55;
                winMin = 1.0;
                winBlocks = 0;
            }
            else if (rms < floor)
            {
                floor = Math.Max(MinFloor, floor * 0.90 + rms * 0.10);
            }

            double openThresh = Math.Max(0.008, floor * 2.3);
            double closeThresh = Math.Max(0.005, floor * 1.6);
            if (rms >= openThresh) holdBlocks = HoldCount;
            else if (holdBlocks > 0 && rms >= closeThresh) holdBlocks = Math.Max(holdBlocks, HoldCount / 2);
            else if (holdBlocks > 0) holdBlocks--;

            double target = holdBlocks > 0 ? 1.0 : IdleGain;
            double g = gain;
            for (int i = 0; i + 3 < bytes; i += 4)
            {
                if (g < target) { g += AttackStep; if (g > target) g = target; }
                else if (g > target) { g -= ReleaseStep; if (g < target) g = target; }
                if (g < 0.999)
                {
                    int sl = (int)Math.Round((short)(pcm[i] | (pcm[i + 1] << 8)) * g);
                    int sr = (int)Math.Round((short)(pcm[i + 2] | (pcm[i + 3] << 8)) * g);
                    pcm[i] = (byte)sl; pcm[i + 1] = (byte)(sl >> 8);
                    pcm[i + 2] = (byte)sr; pcm[i + 3] = (byte)(sr >> 8);
                }
            }
            gain = g;
        }
    }

    /// Owns the capture sources and paces active tracks into ffmpeg pipes.
    /// Turning off unused isolated tracks skips both WASAPI capture and AAC encoding, cutting CPU and file size.
    class AudioEngine
    {
        public const int Tracks = 5;
        public static readonly string[] TrackNames = { "Mix (all + mic)", "Albion", "Discord", "TeamSpeak", "Mic" };
        readonly CaptureSource sys, game, discord, ts, mic;
        readonly PipeOut pSys, pGame, pDis, pTs, pMic;
        readonly MicGate micGate = new MicGate();
        readonly bool micInMix, vad;
        readonly int systemAdvanceFrames, gameAdvanceFrames;
        readonly int micScaleQ12, sysScaleQ12; // Q12 fixed-point gain (4096 = 0 dB); 0 extra CPU at default 0 dB
        // comms timing (optional): who was talking when; levels only, never words
        public class Talk { public DateTime Start, End; public string Who; }
        readonly List<Talk> talk = new List<Talk>();
        readonly Talk[] open = new Talk[3];
        readonly long[] lastLoud = new long[3];
        static readonly string[] Talkers = { "Discord", "TeamSpeak", "You" };
        static int pipeSeq;
        static readonly long vadHoldTicks = System.Diagnostics.Stopwatch.Frequency * 400 / 1000;
        public readonly PipeOut[] Pipes;
        public readonly string[] ActiveTrackNames;
        public readonly bool[] ActiveTrackMono;
        public readonly int[] ActiveTrackBitrateKbps;
        Thread pump;
        long originFrame;
        volatile bool stop;

        public AudioEngine(Config cfg, int fps)
        {
            micInMix = cfg.MicInMix;
            micScaleQ12 = GainQ12(Math.Max(-12, Math.Min(12, cfg.MicGainDb)));
            sysScaleQ12 = GainQ12(Math.Max(-12, Math.Min(6, cfg.SystemGainDb)));
            int systemMs, gameMs;
            AudioSync.Get(cfg, fps, out systemMs, out gameMs);
            systemAdvanceFrames = 48 * Math.Max(-200, Math.Min(200, systemMs));
            gameAdvanceFrames = 48 * Math.Max(-200, Math.Min(200, gameMs));
            vad = cfg.FeatComms;

            bool micOff = string.Equals(cfg.MicDeviceId, "none", StringComparison.OrdinalIgnoreCase);
            bool needGame = cfg.TrackGame;
            bool needDis = cfg.TrackDiscord || vad;
            bool needTs = cfg.TrackTeamSpeak || vad;
            bool needMic = !micOff && (cfg.TrackMic || micInMix || vad);

            sys = new CaptureSource("system", SourceKind.SystemLoopback, null, cfg.OutputDeviceId);
            if (needGame) game = new CaptureSource("albion", SourceKind.Process, delegate { return ProcessScan.FindRoot(cfg.GameExe); });
            if (needDis) discord = new CaptureSource("discord", SourceKind.Process, delegate { return ProcessScan.FindRoot(cfg.DiscordExe); });
            if (needTs) ts = new CaptureSource("teamspeak", SourceKind.Process, delegate { return ProcessScan.FindRoot(cfg.TeamSpeakExe); });
            if (needMic) mic = new CaptureSource("mic", SourceKind.Microphone, null, cfg.MicDeviceId);

            string tag = "zergvod_" + System.Diagnostics.Process.GetCurrentProcess().Id + "_" + Environment.TickCount + "_" + Interlocked.Increment(ref pipeSeq);
            var pipes = new List<PipeOut>();
            var names = new List<string>();
            var mono = new List<bool>();
            var kbps = new List<int>();
            Func<string, bool, int, PipeOut> addPipe = (label, isMono, br) =>
            {
                var p = new PipeOut(tag + "_" + (pipes.Count + 1));
                pipes.Add(p); names.Add(label); mono.Add(isMono); kbps.Add(br);
                return p;
            };
            pSys = addPipe(TrackNames[0], false, cfg.AudioBitrateKbps);
            if (cfg.TrackGame) pGame = addPipe(TrackNames[1], false, 128);
            if (cfg.TrackDiscord) pDis = addPipe(TrackNames[2], true, 80);
            if (cfg.TrackTeamSpeak) pTs = addPipe(TrackNames[3], true, 80);
            if (cfg.TrackMic && !micOff) pMic = addPipe(TrackNames[4], true, 80);
            Pipes = pipes.ToArray();
            ActiveTrackNames = names.ToArray();
            ActiveTrackMono = mono.ToArray();
            ActiveTrackBitrateKbps = kbps.ToArray();
        }

        public DateTime Start()
        {
            sys.Start();
            if (game != null) game.Start();
            if (discord != null) discord.Start();
            if (ts != null) ts.Start();
            if (mic != null) mic.Start();
            stop = false;
            DateTime origin = ProcessScan.PreciseUtcNow();
            originFrame = PcmBuffer.NowFrame();
            pump = new Thread(Pump) { IsBackground = true, Name = "audio-pump", Priority = ThreadPriority.AboveNormal };
            pump.Start();
            return origin;
        }

        public string Describe()
        {
            return "albion " + (game != null ? game.Status : "off")
                + ", discord " + (discord != null ? discord.Status : "off")
                + ", ts " + (ts != null ? ts.Status : "off")
                + ", mic " + (mic != null ? mic.Status : "off");
        }

        void Pump()
        {
            long written = originFrame;
            const int bytes = PipeOut.BlockFrames * 4;
            byte[] scratchDis = discord != null && pDis == null ? new byte[bytes] : null;
            byte[] scratchTs = ts != null && pTs == null ? new byte[bytes] : null;
            byte[] scratchMic = mic != null && pMic == null ? new byte[bytes] : null;
            while (!stop)
            {
                // Allow 120 ms for device packets to arrive. Their sample timestamps remain unchanged.
                long due = PcmBuffer.NowFrame() - 5760 - Math.Max(0, Math.Max(systemAdvanceFrames, gameAdvanceFrames)) - written;
                if (due < PipeOut.BlockFrames)
                {
                    int waitMs = Math.Max(1, Math.Min(15, (int)((PipeOut.BlockFrames - due) / 48)));
                    Thread.Sleep(waitMs);
                    continue;
                }
                // Catch up in timestamp order after a scheduler stall. The two-second sample
                // history supplies recent audio; any older missing samples are emitted as silence.
                // Beyond the pipe queue's 90-second capacity, resume at the live position.
                if (due > 90L * 48000) written += due - PipeOut.BlockFrames;
                var bSys = pSys.RentBlock();
                sys.Buffer.Read(bSys, written + systemAdvanceFrames);

                byte[] bGame = pGame != null ? pGame.RentBlock() : null;
                if (bGame != null && game != null) game.Buffer.Read(bGame, written + gameAdvanceFrames);

                byte[] bDis = pDis != null ? pDis.RentBlock() : scratchDis;
                bool gotDis = false;
                if (bDis != null && discord != null)
                {
                    if (pDis == null) Array.Clear(bDis, 0, bytes);
                    gotDis = discord.Buffer.Read(bDis, written);
                }

                byte[] bTs = pTs != null ? pTs.RentBlock() : scratchTs;
                bool gotTs = false;
                if (bTs != null && ts != null)
                {
                    if (pTs == null) Array.Clear(bTs, 0, bytes);
                    gotTs = ts.Buffer.Read(bTs, written);
                }

                byte[] bMic = pMic != null ? pMic.RentBlock() : scratchMic;
                bool gotMic = false;
                if (bMic != null && mic != null)
                {
                    if (pMic == null) Array.Clear(bMic, 0, bytes);
                    gotMic = mic.Buffer.Read(bMic, written);
                }

                if (gotMic && bMic != null)
                {
                    if (micScaleQ12 != 4096) ApplyGain(bMic, bytes, micScaleQ12);
                    micGate.Process(bMic, bytes);
                }
                if (sysScaleQ12 != 4096) ApplyGain(bSys, bytes, sysScaleQ12);
                if (micInMix && gotMic && bMic != null)
                {
                    MixInto(bSys, bMic, bytes);
                }
                if (vad)
                {
                    if (bDis != null) Detect(0, bDis, bytes, gotDis);
                    if (bTs != null) Detect(1, bTs, bytes, gotTs);
                    if (bMic != null) Detect(2, bMic, bytes, gotMic);
                }
                pSys.Push(bSys);
                if (pGame != null) pGame.Push(bGame);
                if (pDis != null) pDis.Push(bDis);
                if (pTs != null) pTs.Push(bTs);
                if (pMic != null) pMic.Push(bMic);
                written += PipeOut.BlockFrames;
            }
        }

        internal static int GainQ12(int db)
        {
            if (db == 0) return 4096;
            return (int)Math.Round(4096.0 * Math.Pow(10.0, db / 20.0));
        }

        /// Mixes src into dst with a transparent soft-knee limiter above +/-28000 (-1.3 dBFS):
        /// bit-identical below 28000, smoothly prevents harsh digital clipping when a ZvZ engage + boosted mic peak together.
        internal static void MixInto(byte[] dst, byte[] src, int len)
        {
            const int Knee = 28000, Head = 4767; // 28000 + 4767 = 32767
            for (int i = 0; i + 1 < len; i += 2)
            {
                int s = (short)(dst[i] | (dst[i + 1] << 8)) + (short)(src[i] | (src[i + 1] << 8));
                if (s > Knee)
                {
                    int over = s - Knee;
                    s = Knee + (over * Head) / (over + Head);
                    if (s > 32767) s = 32767;
                }
                else if (s < -Knee)
                {
                    int over = -s - Knee;
                    s = -(Knee + (over * Head) / (over + Head));
                    if (s < -32768) s = -32768;
                }
                dst[i] = (byte)s; dst[i + 1] = (byte)(s >> 8);
            }
        }

        /// In-place fixed-point gain scaling on s16le PCM with saturation clamping (zero allocations).
        internal static void ApplyGain(byte[] buf, int len, int scaleQ12)
        {
            if (scaleQ12 == 4096 || buf == null) return;
            for (int i = 0; i + 1 < len; i += 2)
            {
                int s = (short)(buf[i] | buf[i + 1] << 8);
                int v = (s * scaleQ12) >> 12;
                if (v > 32767) v = 32767; else if (v < -32768) v = -32768;
                buf[i] = (byte)v; buf[i + 1] = (byte)(v >> 8);
            }
        }

        /// Level-based voice activity: RMS over 10 ms frames above about -42 dBFS, held for 400 ms.
        void Detect(int k, byte[] b, int bytes, bool hasAudio)
        {
            long now = System.Diagnostics.Stopwatch.GetTimestamp();
            bool loud = false;
            if (hasAudio)
            {
                for (int off = 0; off + 1920 <= bytes && !loud; off += 1920)
                {
                    double sum = 0;
                    // Check both L and R channels (mono USB/XLR mics may feed right channel only)
                    for (int i = off; i < off + 1920; i += 2) { int v = (short)(b[i] | b[i + 1] << 8); sum += (double)v * v; }
                    if (sum / 960 > 260 * 260) loud = true;
                }
            }
            lock (talk)
            {
                if (loud)
                {
                    lastLoud[k] = now;
                    if (open[k] == null) { open[k] = new Talk { Start = DateTime.UtcNow, Who = Talkers[k] }; }
                }
                else if (open[k] != null && now - lastLoud[k] > vadHoldTicks)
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
            // Signal all capture threads to exit in parallel before joining so Disarm/restart is instant.
            sys.RequestStop();
            if (game != null) game.RequestStop();
            if (discord != null) discord.RequestStop();
            if (ts != null) ts.RequestStop();
            if (mic != null) mic.RequestStop();
            if (pump != null) pump.Join(1000);
            sys.JoinStop();
            if (game != null) game.JoinStop();
            if (discord != null) discord.JoinStop();
            if (ts != null) ts.JoinStop();
            if (mic != null) mic.JoinStop();
            foreach (var p in Pipes) p.Close();
        }

        /// Quick 1.5-second live audio diagnostic for Settings: checks output, microphone (with live peak dB),
        /// and per-app capture status for Albion, Discord, and TeamSpeak.
        public static string ProbeLive(Config cfg, string outputId, string micId)
        {
            bool micOff = string.Equals(micId, "none", StringComparison.OrdinalIgnoreCase);
            var sSys = new CaptureSource("system", SourceKind.SystemLoopback, null, outputId);
            var sMic = micOff ? null : new CaptureSource("mic", SourceKind.Microphone, null, micId);
            var sGame = new CaptureSource("albion", SourceKind.Process, delegate { return ProcessScan.FindRoot(cfg.GameExe); });
            var sDis = new CaptureSource("discord", SourceKind.Process, delegate { return ProcessScan.FindRoot(cfg.DiscordExe); });
            var sTs = new CaptureSource("teamspeak", SourceKind.Process, delegate { return ProcessScan.FindRoot(cfg.TeamSpeakExe); });
            sSys.Start(); if (sMic != null) sMic.Start(); sGame.Start(); sDis.Start(); sTs.Start();
            try
            {
                long start = PcmBuffer.NowFrame();
                Thread.Sleep(1500);
                Func<CaptureSource, string, string> describe = (src, label) =>
                {
                    if (src == null) return label + ": off";
                    string st = src.Status;
                    if (!st.StartsWith("capturing")) return label + ": " + st;
                    var pcm = new byte[48000 * 4]; // 1 s sample window
                    double peak = 0;
                    if (src.Buffer.Read(pcm, start + 14400))
                    {
                        for (int i = 0; i + 1 < pcm.Length; i += 2)
                        {
                            double v = Math.Abs((short)(pcm[i] | (pcm[i + 1] << 8))) / 32768.0;
                            if (v > peak) peak = v;
                        }
                    }
                    if (peak > 0.002)
                    {
                        int db = (int)Math.Round(20.0 * Math.Log10(peak));
                        return label + ": " + st + " (signal " + db + " dB)";
                    }
                    return label + ": " + st + " (quiet right now)";
                };
                var lines = new List<string>
                {
                    describe(sSys, "Output audio"),
                    describe(sMic, "Microphone"),
                    describe(sGame, "Albion"),
                    describe(sDis, "Discord"),
                    describe(sTs, "TeamSpeak")
                };
                if (!micOff)
                {
                    string outName = CaptureSource.DeviceName(0, outputId), micName = CaptureSource.DeviceName(1, micId);
                    if (SameHeadset(outName, micName))
                        lines.Add("\nTip: Output and Microphone are on the same headset (" + outName + "). If Albion audio changes while recording, pick your PC mic or \"None\" under Microphone.");
                }
                return string.Join("\n", lines.ToArray());
            }
            finally { sSys.Stop(); if (sMic != null) sMic.Stop(); sGame.Stop(); sDis.Stop(); sTs.Stop(); }
        }

        internal static bool SameHeadset(string outputName, string micName)
        {
            if (string.IsNullOrEmpty(outputName) || string.IsNullOrEmpty(micName)) return false;
            int a0 = outputName.IndexOf('('), a1 = outputName.LastIndexOf(')');
            int b0 = micName.IndexOf('('), b1 = micName.LastIndexOf(')');
            string a = a0 >= 0 && a1 > a0 ? outputName.Substring(a0 + 1, a1 - a0 - 1).Trim() : outputName.Trim();
            string b = b0 >= 0 && b1 > b0 ? micName.Substring(b0 + 1, b1 - b0 - 1).Trim() : micName.Trim();
            if (a.Length < 4 || b.Length < 4) return false;
            if (!string.Equals(a, b, StringComparison.OrdinalIgnoreCase)) return false;
            string low = (outputName + " " + micName).ToLowerInvariant();
            return low.Contains("headset") || low.Contains("hands-free") || low.Contains("airpods")
                || low.Contains("bluetooth") || low.Contains("plantronics") || low.Contains("poly")
                || low.Contains("jabra") || low.Contains("earphone") || low.Contains("buds");
        }
    }
}
