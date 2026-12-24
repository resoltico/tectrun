// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis
using System;
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Security;
using System.Text;
using System.Threading;

namespace Tectrun.Qualification
{
    // Test-only launcher for a disposable local account with no admin group.
    public static class StandardUserProcess
    {
        private const int LogonInteractive = 2;
        private const uint CreateNoWindow = 0x08000000;
        private const uint UnicodeEnvironment = 0x00000400;
        private const uint WaitTimeout = 258;
        private const uint CreateSuspended = 0x00000004;
        private const uint LogonWithProfile = 1;
        private const int JobBasicAccountingInformation = 1;
        private const int JobExtendedLimitInformation = 9;
        private const uint KillOnJobClose = 0x00002000;
        private const int ReclaimMilliseconds = 10000;

        [StructLayout(LayoutKind.Sequential)]
        private struct StartupInfo
        {
            public uint Size;
            public IntPtr Reserved, Desktop, Title;
            public uint X, Y, Width, Height, Columns, Rows, FillAttribute, Flags;
            public ushort ShowWindow, ReservedSize;
            public IntPtr ReservedData, Input, Output, Error;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct ProcessInformation
        {
            public IntPtr Process, Thread;
            public uint ProcessId, ThreadId;
        }

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        private struct ProfileInfo
        {
            public uint Size, Flags;
            public string UserName, ProfilePath, DefaultPath, ServerName, PolicyPath;
            public IntPtr Profile;
        }

        [DllImport("userenv.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern bool LoadUserProfileW(IntPtr token, ref ProfileInfo profile);

        [DllImport("userenv.dll", SetLastError = true)]
        private static extern bool UnloadUserProfile(IntPtr token, IntPtr profile);

        [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern bool LogonUser(
            string user, string domain, IntPtr password, int logonType, int provider, out IntPtr token);

        [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern bool CreateProcessAsUserW(
            IntPtr token, string application, StringBuilder commandLine, IntPtr processAttributes,
            IntPtr threadAttributes, bool inheritHandles, uint creationFlags, IntPtr environment,
            string directory, ref StartupInfo startup,
            out ProcessInformation process);

        [DllImport("userenv.dll", SetLastError = true)]
        private static extern bool CreateEnvironmentBlock(out IntPtr environment, IntPtr token, bool inherit);

        [DllImport("userenv.dll")]
        private static extern bool DestroyEnvironmentBlock(IntPtr environment);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool CloseHandle(IntPtr handle);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern uint WaitForSingleObject(IntPtr handle, uint milliseconds);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool TerminateProcess(IntPtr process, uint exitCode);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool GetExitCodeProcess(IntPtr process, out int exitCode);

        [StructLayout(LayoutKind.Sequential)]
        private struct JobAccounting
        {
            public long UserTime, KernelTime, PeriodUserTime, PeriodKernelTime;
            public uint PageFaultCount, TotalProcesses, ActiveProcesses, TerminatedProcesses;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct JobBasicLimits
        {
            public long PerProcessUserTime, PerJobUserTime;
            public uint LimitFlags;
            public UIntPtr MinimumWorkingSet, MaximumWorkingSet;
            public uint ActiveProcessLimit;
            public UIntPtr Affinity;
            public uint PriorityClass, SchedulingClass;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct JobIoCounters
        {
            public ulong ReadOperations, WriteOperations, OtherOperations;
            public ulong ReadBytes, WriteBytes, OtherBytes;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct JobExtendedLimits
        {
            public JobBasicLimits Basic;
            public JobIoCounters Io;
            public UIntPtr ProcessMemoryLimit, JobMemoryLimit, PeakProcessMemory, PeakJobMemory;
        }

        [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern bool CreateProcessWithLogonW(
            string user, string domain, IntPtr password, uint logonFlags, string application,
            StringBuilder commandLine, uint creationFlags, IntPtr environment,
            string directory, ref StartupInfo startup, out ProcessInformation process);

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern IntPtr CreateJobObject(IntPtr attributes, string name);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool SetInformationJobObject(
            IntPtr job, int informationClass, ref JobExtendedLimits information, uint length);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool TerminateJobObject(IntPtr job, uint exitCode);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool QueryInformationJobObject(
            IntPtr job, int informationClass, out JobAccounting information, uint length, IntPtr returnedLength);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern uint ResumeThread(IntPtr thread);

        private static ProcessInformation StartSuspended(
            bool system, bool loadProfile, string user, IntPtr secret, string executable, string arguments, string directory,
            ref IntPtr token, ref IntPtr profileHandle)
        {
            var commandLine = new StringBuilder("\"" + executable + "\" " + arguments);
            var startup = new StartupInfo { Size = (uint)Marshal.SizeOf(typeof(StartupInfo)) };
            const uint flags = CreateNoWindow | CreateSuspended | UnicodeEnvironment;
            ProcessInformation process;
            if (!system)
            {
                uint logonFlags = loadProfile ? LogonWithProfile : 0;
                if (!CreateProcessWithLogonW(user, ".", secret, logonFlags, executable,
                    commandLine, flags, IntPtr.Zero, directory, ref startup, out process))
                    throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not start the standard-user worker.");
                return process;
            }

            if (!LogonUser(user, ".", secret, LogonInteractive, 0, out token))
                throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not log on the disposable account.");
            if (loadProfile)
            {
                var profile = new ProfileInfo
                {
                    Size = (uint)Marshal.SizeOf(typeof(ProfileInfo)),
                    Flags = 1, // PI_NOUI
                    UserName = user,
                };
                if (!LoadUserProfileW(token, ref profile))
                    throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not load the disposable account profile.");
                profileHandle = profile.Profile;
            }
            IntPtr desktop = IntPtr.Zero;
            IntPtr environment = IntPtr.Zero;
            try
            {
                if (!CreateEnvironmentBlock(out environment, token, false))
                    throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not load the worker environment.");
                // An empty desktop selects the new logon's noninteractive station.
                desktop = Marshal.StringToHGlobalUni("");
                startup.Desktop = desktop;
                if (!CreateProcessAsUserW(token, executable, commandLine, IntPtr.Zero, IntPtr.Zero, false,
                    flags, environment, directory, ref startup, out process))
                    throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not start the standard-user worker.");
                return process;
            }
            finally
            {
                if (environment != IntPtr.Zero)
                    DestroyEnvironmentBlock(environment);
                Marshal.FreeHGlobal(desktop);
            }
        }

        private static uint ActiveProcesses(IntPtr job)
        {
            JobAccounting accounting;
            if (!QueryInformationJobObject(job, JobBasicAccountingInformation, out accounting,
                (uint)Marshal.SizeOf(typeof(JobAccounting)), IntPtr.Zero))
                throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not query the standard-user job.");
            return accounting.ActiveProcesses;
        }

        private static void ReclaimJob(IntPtr job)
        {
            if (ActiveProcesses(job) == 0)
                return;
            if (!TerminateJobObject(job, 1))
                throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not terminate the standard-user job.");
            var clock = Stopwatch.StartNew();
            while (ActiveProcesses(job) != 0)
            {
                if (clock.ElapsedMilliseconds >= ReclaimMilliseconds)
                    throw new TimeoutException("Standard-user descendants did not exit after job termination.");
                Thread.Sleep(20);
            }
        }

        public static int Run(bool system, bool loadProfile, string user, SecureString password, string executable,
            string arguments, string directory, uint timeoutMilliseconds)
        {
            IntPtr job = CreateJobObject(IntPtr.Zero, null);
            if (job == IntPtr.Zero)
                throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not create the standard-user job.");
            ProcessInformation process = new ProcessInformation();
            bool assigned = false;
            IntPtr token = IntPtr.Zero;
            IntPtr profile = IntPtr.Zero;
            Exception failure = null;
            try
            {
                var limits = new JobExtendedLimits { Basic = new JobBasicLimits { LimitFlags = KillOnJobClose } };
                // The unnamed job handle stays with this supervisor. Abrupt exit closes it.
                if (!SetInformationJobObject(job, JobExtendedLimitInformation, ref limits,
                    (uint)Marshal.SizeOf(typeof(JobExtendedLimits))))
                    throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not configure standard-user job cleanup.");
                IntPtr secret = Marshal.SecureStringToGlobalAllocUnicode(password);
                try
                {
                    process = StartSuspended(system, loadProfile, user, secret, executable, arguments, directory,
                        ref token, ref profile);
                }
                finally { Marshal.ZeroFreeGlobalAllocUnicode(secret); }

                // Assign before the first instruction so descendants cannot miss the job.
                if (!AssignProcessToJobObject(job, process.Process))
                    throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not contain the standard-user worker.");
                assigned = true;
                if (ResumeThread(process.Thread) == uint.MaxValue)
                    throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not resume the standard-user worker.");
                uint wait = WaitForSingleObject(process.Process, timeoutMilliseconds);
                if (wait == WaitTimeout)
                    throw new TimeoutException("The standard-user worker timed out.");
                int status;
                if (wait != 0 || !GetExitCodeProcess(process.Process, out status))
                    throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not read the worker exit status.");
                return status;
            }
            catch (Exception error)
            {
                failure = error;
                throw;
            }
            finally
            {
                try
                {
                    if (assigned)
                        ReclaimJob(job);
                    else if (process.Process != IntPtr.Zero)
                    {
                        if (!TerminateProcess(process.Process, 1))
                            throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not terminate the suspended worker.");
                        if (WaitForSingleObject(process.Process, ReclaimMilliseconds) != 0)
                            throw new TimeoutException("The suspended worker did not exit.");
                    }
                    if (profile != IntPtr.Zero && !UnloadUserProfile(token, profile))
                        throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not unload the disposable account profile.");
                }
                catch (Exception cleanup)
                {
                    if (failure != null)
                        throw new AggregateException(failure.Message, failure, cleanup);
                    throw;
                }
                finally
                {
                    if (process.Thread != IntPtr.Zero)
                        CloseHandle(process.Thread);
                    if (process.Process != IntPtr.Zero)
                        CloseHandle(process.Process);
                    CloseHandle(job);
                    if (token != IntPtr.Zero)
                        CloseHandle(token);
                }
            }
        }
    }
}
