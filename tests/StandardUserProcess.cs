// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security;
using System.Text;

namespace Tectrun.Qualification
{
    // Test-only launcher for a disposable local account with no admin group.
    public static class StandardUserProcess
    {
        private const int LogonInteractive = 2;
        private const uint CreateNoWindow = 0x08000000;
        private const uint UnicodeEnvironment = 0x00000400;
        private const uint WaitTimeout = 258;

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

        public static int Run(string user, SecureString password, string executable, string arguments, string directory)
        {
            IntPtr token;
            IntPtr secret = Marshal.SecureStringToGlobalAllocUnicode(password);
            try
            {
                if (!LogonUser(user, ".", secret, LogonInteractive, 0, out token))
                    throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not log on the disposable account.");
            }
            finally { Marshal.ZeroFreeGlobalAllocUnicode(secret); }

            try
            {
                IntPtr desktop = Marshal.StringToHGlobalUni("");
                IntPtr environment = IntPtr.Zero;
                var commandLine = new StringBuilder("\"" + executable + "\" " + arguments);
                ProcessInformation process;
                try
                {
                    if (!CreateEnvironmentBlock(out environment, token, false))
                        throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not load the worker environment.");
                    // An empty desktop selects the new logon's noninteractive station.
                    var startup = new StartupInfo { Size = (uint)Marshal.SizeOf(typeof(StartupInfo)), Desktop = desktop };
                    if (!CreateProcessAsUserW(token, executable, commandLine, IntPtr.Zero, IntPtr.Zero, false,
                        CreateNoWindow | UnicodeEnvironment, environment, directory, ref startup, out process))
                        throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not start the standard-user worker.");
                }
                finally
                {
                    if (environment != IntPtr.Zero)
                        DestroyEnvironmentBlock(environment);
                    Marshal.FreeHGlobal(desktop);
                }
                try
                {
                    uint wait = WaitForSingleObject(process.Process, 300000);
                    if (wait == WaitTimeout)
                    {
                        TerminateProcess(process.Process, 1);
                        WaitForSingleObject(process.Process, 5000);
                        throw new TimeoutException("The standard-user worker timed out.");
                    }
                    int status;
                    if (wait != 0 || !GetExitCodeProcess(process.Process, out status))
                        throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not read the worker exit status.");
                    return status;
                }
                finally
                {
                    CloseHandle(process.Thread);
                    CloseHandle(process.Process);
                }
            }
            finally { CloseHandle(token); }
        }
    }
}
