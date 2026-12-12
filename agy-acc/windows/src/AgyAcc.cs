using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using Microsoft.Win32;

namespace AntigravityAccountManager
{
    internal sealed class BackupItem
    {
        public string Name;
        public string Username;
        public string SavedAt;
        public bool HasToken;
        public string DirPath;
    }

    internal static class Win32Native
    {
        public const uint CRED_TYPE_GENERIC = 1;
        public const uint CRED_PERSIST_LOCAL_MACHINE = 2;
        public const int ERROR_NOT_FOUND = 1168;

        public const string TargetName = "gemini:antigravity";
        public const string AccountUser = "antigravity";
        public const string CommentLabel = "Password for 'antigravity' on 'gemini'";

        private const uint MOVEFILE_REPLACE_EXISTING = 0x1;
        private const uint MOVEFILE_WRITE_THROUGH = 0x8;

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        private struct CREDENTIALW
        {
            public uint Flags;
            public uint Type;
            public IntPtr TargetName;
            public IntPtr Comment;
            public System.Runtime.InteropServices.ComTypes.FILETIME LastWritten;
            public uint CredentialBlobSize;
            public IntPtr CredentialBlob;
            public uint Persist;
            public uint AttributeCount;
            public IntPtr Attributes;
            public IntPtr TargetAlias;
            public IntPtr UserName;
        }

        [DllImport("advapi32.dll", EntryPoint = "CredReadW", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern bool CredRead(string target, uint type, int reservedFlag, out IntPtr credentialPtr);

        [DllImport("advapi32.dll", EntryPoint = "CredWriteW", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern bool CredWrite([In] ref CREDENTIALW userCredential, uint flags);

        [DllImport("advapi32.dll", EntryPoint = "CredDeleteW", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern bool CredDelete(string target, uint type, int flags);

        [DllImport("advapi32.dll", EntryPoint = "CredFree", SetLastError = true)]
        private static extern void CredFree([In] IntPtr cred);

        [DllImport("kernel32.dll", EntryPoint = "MoveFileExW", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern bool MoveFileEx(string existingFileName, string newFileName, uint flags);

        [DllImport("user32.dll", CharSet = CharSet.Auto, SetLastError = true)]
        private static extern IntPtr SendMessageTimeout(
            IntPtr hWnd,
            uint msg,
            UIntPtr wParam,
            string lParam,
            uint fuFlags,
            uint uTimeout,
            out UIntPtr lpdwResult);

        public static bool HasKeyringToken()
        {
            IntPtr ptr = IntPtr.Zero;
            try
            {
                if (!CredRead(TargetName, CRED_TYPE_GENERIC, 0, out ptr) || ptr == IntPtr.Zero)
                    return false;
                CREDENTIALW cred = (CREDENTIALW)Marshal.PtrToStructure(ptr, typeof(CREDENTIALW));
                return cred.CredentialBlobSize > 0 && cred.CredentialBlob != IntPtr.Zero;
            }
            finally
            {
                if (ptr != IntPtr.Zero)
                    CredFree(ptr);
            }
        }

        public static byte[] ReadKeyringToken()
        {
            IntPtr ptr = IntPtr.Zero;
            try
            {
                if (!CredRead(TargetName, CRED_TYPE_GENERIC, 0, out ptr) || ptr == IntPtr.Zero)
                    return null;
                CREDENTIALW cred = (CREDENTIALW)Marshal.PtrToStructure(ptr, typeof(CREDENTIALW));
                if (cred.CredentialBlobSize == 0 || cred.CredentialBlob == IntPtr.Zero)
                    return null;
                byte[] blob = new byte[cred.CredentialBlobSize];
                Marshal.Copy(cred.CredentialBlob, blob, 0, blob.Length);
                return blob;
            }
            finally
            {
                if (ptr != IntPtr.Zero)
                    CredFree(ptr);
            }
        }

        public static bool StoreKeyringToken(byte[] token)
        {
            if (token == null || token.Length == 0)
                return false;

            IntPtr targetPtr = IntPtr.Zero;
            IntPtr userPtr = IntPtr.Zero;
            IntPtr commentPtr = IntPtr.Zero;
            IntPtr blobPtr = IntPtr.Zero;
            try
            {
                targetPtr = Marshal.StringToCoTaskMemUni(TargetName);
                userPtr = Marshal.StringToCoTaskMemUni(AccountUser);
                commentPtr = Marshal.StringToCoTaskMemUni(CommentLabel);
                blobPtr = Marshal.AllocCoTaskMem(token.Length);
                Marshal.Copy(token, 0, blobPtr, token.Length);

                CREDENTIALW cred = new CREDENTIALW();
                cred.Flags = 0;
                cred.Type = CRED_TYPE_GENERIC;
                cred.TargetName = targetPtr;
                cred.UserName = userPtr;
                cred.Comment = commentPtr;
                cred.CredentialBlobSize = (uint)token.Length;
                cred.CredentialBlob = blobPtr;
                cred.Persist = CRED_PERSIST_LOCAL_MACHINE;
                cred.AttributeCount = 0;
                cred.Attributes = IntPtr.Zero;
                cred.TargetAlias = IntPtr.Zero;

                return CredWrite(ref cred, 0);
            }
            finally
            {
                if (blobPtr != IntPtr.Zero)
                {
                    for (int i = 0; i < token.Length; i++)
                        Marshal.WriteByte(blobPtr, i, 0);
                    Marshal.FreeCoTaskMem(blobPtr);
                }
                if (commentPtr != IntPtr.Zero) Marshal.FreeCoTaskMem(commentPtr);
                if (userPtr != IntPtr.Zero) Marshal.FreeCoTaskMem(userPtr);
                if (targetPtr != IntPtr.Zero) Marshal.FreeCoTaskMem(targetPtr);
            }
        }

        public static void ClearKeyringToken()
        {
            CredDelete(TargetName, CRED_TYPE_GENERIC, 0);
        }

        public static void AtomicReplaceFile(string tempPath, string destPath)
        {
            if (!MoveFileEx(tempPath, destPath, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH))
            {
                if (File.Exists(destPath))
                    File.Delete(destPath);
                File.Move(tempPath, destPath);
            }
        }

        public static void BroadcastEnvChange()
        {
            UIntPtr result;
            SendMessageTimeout(new IntPtr(0xffff), 0x001A, UIntPtr.Zero, "Environment", 0x0002, 2000, out result);
        }
    }

    #region Minimal Exact RFC-8259 JSON Parser & Writer (Order-Preserving)

    internal sealed class JsonNumber
    {
        public readonly string Raw;
        public JsonNumber(string raw) { Raw = raw; }
        public override string ToString() { return Raw; }
    }

    internal sealed class JsonObject
    {
        public readonly List<KeyValuePair<string, object>> Entries = new List<KeyValuePair<string, object>>();

        public object Get(string key)
        {
            for (int i = 0; i < Entries.Count; i++)
            {
                if (string.Equals(Entries[i].Key, key, StringComparison.Ordinal))
                    return Entries[i].Value;
            }
            return null;
        }

        public string GetString(string key, string fallback = "")
        {
            object v = Get(key);
            if (v == null) return fallback;
            if (v is string) return (string)v;
            if (v is bool) return ((bool)v) ? "true" : "false";
            return v.ToString();
        }

        public void Set(string key, object value)
        {
            for (int i = 0; i < Entries.Count; i++)
            {
                if (string.Equals(Entries[i].Key, key, StringComparison.Ordinal))
                {
                    Entries[i] = new KeyValuePair<string, object>(key, value);
                    return;
                }
            }
            Entries.Add(new KeyValuePair<string, object>(key, value));
        }

        public bool Remove(string key)
        {
            bool removed = false;
            for (int i = Entries.Count - 1; i >= 0; i--)
            {
                if (string.Equals(Entries[i].Key, key, StringComparison.Ordinal))
                {
                    Entries.RemoveAt(i);
                    removed = true;
                }
            }
            return removed;
        }
    }

    internal static class SimpleJson
    {
        public static JsonObject ParseObject(string json)
        {
            int idx = 0;
            object val = ParseValue(json, ref idx);
            return val as JsonObject ?? new JsonObject();
        }

        public static string Serialize(object value)
        {
            StringBuilder sb = new StringBuilder();
            WriteValue(sb, value, 0);
            sb.Append('\n');
            return sb.ToString();
        }

        private static void SkipWs(string s, ref int i)
        {
            while (i < s.Length)
            {
                char c = s[i];
                if (c == ' ' || c == '\t' || c == '\r' || c == '\n' || c == '\uFEFF')
                    i++;
                else
                    break;
            }
        }

        private static object ParseValue(string s, ref int i)
        {
            SkipWs(s, ref i);
            if (i >= s.Length) throw new FormatException("Unexpected end of JSON");
            char c = s[i];
            if (c == '{') return ParseObj(s, ref i);
            if (c == '[') return ParseArr(s, ref i);
            if (c == '"') return ParseStr(s, ref i);
            if (c == 't' && i + 4 <= s.Length && s.Substring(i, 4) == "true") { i += 4; return true; }
            if (c == 'f' && i + 5 <= s.Length && s.Substring(i, 5) == "false") { i += 5; return false; }
            if (c == 'n' && i + 4 <= s.Length && s.Substring(i, 4) == "null") { i += 4; return null; }
            if (c == '-' || (c >= '0' && c <= '9')) return ParseNum(s, ref i);
            throw new FormatException("Unexpected token in JSON at " + i);
        }

        private static JsonObject ParseObj(string s, ref int i)
        {
            JsonObject obj = new JsonObject();
            i++; // '{'
            SkipWs(s, ref i);
            if (i < s.Length && s[i] == '}') { i++; return obj; }
            while (i < s.Length)
            {
                SkipWs(s, ref i);
                string key = ParseStr(s, ref i);
                SkipWs(s, ref i);
                if (i >= s.Length || s[i] != ':') throw new FormatException("Expected ':' in JSON object");
                i++;
                object val = ParseValue(s, ref i);
                obj.Set(key, val);
                SkipWs(s, ref i);
                if (i < s.Length && s[i] == ',') { i++; continue; }
                if (i < s.Length && s[i] == '}') { i++; return obj; }
                throw new FormatException("Expected ',' or '}' in JSON object");
            }
            throw new FormatException("Unterminated JSON object");
        }

        private static List<object> ParseArr(string s, ref int i)
        {
            List<object> arr = new List<object>();
            i++; // '['
            SkipWs(s, ref i);
            if (i < s.Length && s[i] == ']') { i++; return arr; }
            while (i < s.Length)
            {
                arr.Add(ParseValue(s, ref i));
                SkipWs(s, ref i);
                if (i < s.Length && s[i] == ',') { i++; continue; }
                if (i < s.Length && s[i] == ']') { i++; return arr; }
                throw new FormatException("Expected ',' or ']' in JSON array");
            }
            throw new FormatException("Unterminated JSON array");
        }

        private static string ParseStr(string s, ref int i)
        {
            if (i >= s.Length || s[i] != '"') throw new FormatException("Expected '\"'");
            i++;
            StringBuilder sb = new StringBuilder();
            while (i < s.Length)
            {
                char c = s[i++];
                if (c == '"') return sb.ToString();
                if (c == '\\')
                {
                    if (i >= s.Length) throw new FormatException("Unterminated escape");
                    char esc = s[i++];
                    switch (esc)
                    {
                        case '"': sb.Append('"'); break;
                        case '\\': sb.Append('\\'); break;
                        case '/': sb.Append('/'); break;
                        case 'b': sb.Append('\b'); break;
                        case 'f': sb.Append('\f'); break;
                        case 'n': sb.Append('\n'); break;
                        case 'r': sb.Append('\r'); break;
                        case 't': sb.Append('\t'); break;
                        case 'u':
                            if (i + 4 > s.Length) throw new FormatException("Invalid unicode escape");
                            ushort code = ushort.Parse(s.Substring(i, 4), NumberStyles.HexNumber, CultureInfo.InvariantCulture);
                            i += 4;
                            sb.Append((char)code);
                            break;
                        default:
                            sb.Append(esc);
                            break;
                    }
                }
                else
                {
                    sb.Append(c);
                }
            }
            throw new FormatException("Unterminated string");
        }

        private static JsonNumber ParseNum(string s, ref int i)
        {
            int start = i;
            while (i < s.Length)
            {
                char c = s[i];
                if ((c >= '0' && c <= '9') || c == '-' || c == '+' || c == '.' || c == 'e' || c == 'E')
                    i++;
                else
                    break;
            }
            return new JsonNumber(s.Substring(start, i - start));
        }

        private static void WriteValue(StringBuilder sb, object val, int indent)
        {
            if (val == null) { sb.Append("null"); return; }
            if (val is bool) { sb.Append(((bool)val) ? "true" : "false"); return; }
            if (val is JsonNumber) { sb.Append(((JsonNumber)val).Raw); return; }
            if (val is int || val is long || val is double)
            {
                sb.Append(Convert.ToString(val, CultureInfo.InvariantCulture));
                return;
            }
            if (val is string)
            {
                WriteString(sb, (string)val);
                return;
            }
            JsonObject obj = val as JsonObject;
            if (obj != null)
            {
                if (obj.Entries.Count == 0) { sb.Append("{}"); return; }
                sb.Append("{\n");
                for (int i = 0; i < obj.Entries.Count; i++)
                {
                    sb.Append(' ', (indent + 1) * 2);
                    WriteString(sb, obj.Entries[i].Key);
                    sb.Append(": ");
                    WriteValue(sb, obj.Entries[i].Value, indent + 1);
                    if (i + 1 < obj.Entries.Count) sb.Append(',');
                    sb.Append('\n');
                }
                sb.Append(' ', indent * 2);
                sb.Append('}');
                return;
            }
            List<object> arr = val as List<object>;
            if (arr != null)
            {
                if (arr.Count == 0) { sb.Append("[]"); return; }
                sb.Append("[\n");
                for (int i = 0; i < arr.Count; i++)
                {
                    sb.Append(' ', (indent + 1) * 2);
                    WriteValue(sb, arr[i], indent + 1);
                    if (i + 1 < arr.Count) sb.Append(',');
                    sb.Append('\n');
                }
                sb.Append(' ', indent * 2);
                sb.Append(']');
                return;
            }
            WriteString(sb, val.ToString());
        }

        private static void WriteString(StringBuilder sb, string s)
        {
            sb.Append('"');
            for (int i = 0; i < s.Length; i++)
            {
                char c = s[i];
                switch (c)
                {
                    case '"': sb.Append("\\\""); break;
                    case '\\': sb.Append("\\\\"); break;
                    case '\b': sb.Append("\\b"); break;
                    case '\f': sb.Append("\\f"); break;
                    case '\n': sb.Append("\\n"); break;
                    case '\r': sb.Append("\\r"); break;
                    case '\t': sb.Append("\\t"); break;
                    default:
                        if (c < 0x20)
                            sb.AppendFormat(CultureInfo.InvariantCulture, "\\u{0:x4}", (int)c);
                        else
                            sb.Append(c);
                        break;
                }
            }
            sb.Append('"');
        }
    }

    #endregion

    #region Core Account Manager Operations

    internal static class AccountService
    {
        public static readonly string BackupRoot = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "agy-accounts");

        public static readonly string AppStoragePath = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData),
            "Antigravity",
            "app_storage.json");

        public static readonly string CredScopePrimary = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData),
            "antigravity",
            "credential-user-scope");

        public static readonly string CredScopeSecondary = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),
            ".config",
            "antigravity",
            "credential-user-scope");

        public static readonly string DesktopDir = Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory);

        private static readonly HashSet<string> ReservedNames = new HashSet<string>(StringComparer.OrdinalIgnoreCase)
        {
            "CON", "PRN", "AUX", "NUL",
            "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
            "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9"
        };

        public static void EnsureBackupRoot()
        {
            if (!Directory.Exists(BackupRoot))
            {
                Directory.CreateDirectory(BackupRoot);
                LockDownDirectoryAcl(BackupRoot);
            }
        }

        private static void LockDownDirectoryAcl(string dirPath)
        {
            try
            {
                WindowsIdentity identity = WindowsIdentity.GetCurrent();
                if (identity == null || identity.User == null) return;

                DirectoryInfo di = new DirectoryInfo(dirPath);
                DirectorySecurity sec = di.GetAccessControl();
                sec.SetAccessRuleProtection(true, false);
                foreach (FileSystemAccessRule rule in sec.GetAccessRules(true, true, typeof(SecurityIdentifier)))
                    sec.RemoveAccessRule(rule);

                FileSystemRights full = FileSystemRights.FullControl;
                InheritanceFlags inh = InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit;
                sec.AddAccessRule(new FileSystemAccessRule(identity.User, full, inh, PropagationFlags.None, AccessControlType.Allow));
                sec.AddAccessRule(new FileSystemAccessRule(new SecurityIdentifier(WellKnownSidType.LocalSystemSid, null), full, inh, PropagationFlags.None, AccessControlType.Allow));
                sec.AddAccessRule(new FileSystemAccessRule(new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null), full, inh, PropagationFlags.None, AccessControlType.Allow));
                di.SetAccessControl(sec);
            }
            catch
            {
                // Non-NTFS or restricted environment; safe to ignore.
            }
        }

        public static string SanitizeName(string raw)
        {
            if (raw == null) return "_";
            string cleaned = raw.Trim();
            const string winForbidden = "<>:\"/\\|?*";
            char[] invalid = Path.GetInvalidFileNameChars();
            StringBuilder sb = new StringBuilder(cleaned.Length);
            for (int i = 0; i < cleaned.Length; i++)
            {
                char c = cleaned[i];
                if (c < 32 || winForbidden.IndexOf(c) >= 0 || Array.IndexOf(invalid, c) >= 0)
                    sb.Append('_');
                else
                    sb.Append(c);
            }
            cleaned = sb.ToString().TrimEnd('.', ' ');
            if (cleaned.Length == 0 || cleaned == "." || cleaned == ".." || ReservedNames.Contains(cleaned))
                return "_";
            return cleaned;
        }

        public static bool IsAppRunning()
        {
            Process[] procs = Process.GetProcessesByName("Antigravity");
            bool running = procs != null && procs.Length > 0;
            if (procs != null)
            {
                for (int i = 0; i < procs.Length; i++)
                    procs[i].Dispose();
            }
            return running;
        }

        public static void StopApp()
        {
            if (!IsAppRunning()) return;

            Process[] initial = Process.GetProcessesByName("Antigravity");
            try
            {
                for (int i = 0; i < initial.Length; i++)
                {
                    try
                    {
                        if (initial[i].MainWindowHandle != IntPtr.Zero)
                            initial[i].CloseMainWindow();
                    }
                    catch { }
                }
            }
            finally
            {
                for (int i = 0; i < initial.Length; i++) initial[i].Dispose();
            }

            for (int tick = 0; tick < 20; tick++)
            {
                if (!IsAppRunning()) return;
                Thread.Sleep(250);
            }

            Process[] remaining = Process.GetProcessesByName("Antigravity");
            try
            {
                for (int i = 0; i < remaining.Length; i++)
                {
                    try { remaining[i].Kill(); } catch { }
                }
            }
            finally
            {
                for (int i = 0; i < remaining.Length; i++) remaining[i].Dispose();
            }
            Thread.Sleep(400);
        }

        public static bool LaunchApp()
        {
            string[] candidates = new string[]
            {
                Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Programs", "Antigravity", "Antigravity.exe"),
                Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "Antigravity", "Antigravity.exe"),
                Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "Microsoft", "Windows", "Start Menu", "Programs", "Antigravity", "Antigravity.lnk"),
                Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "Microsoft", "Windows", "Start Menu", "Programs", "Antigravity.lnk")
            };

            for (int i = 0; i < candidates.Length; i++)
            {
                if (File.Exists(candidates[i]))
                {
                    try
                    {
                        ProcessStartInfo psi = new ProcessStartInfo(candidates[i]);
                        psi.UseShellExecute = true;
                        Process.Start(psi);
                        return true;
                    }
                    catch { }
                }
            }
            return false;
        }

        public static JsonObject ReadAppStorage()
        {
            if (!File.Exists(AppStoragePath))
                return new JsonObject();
            try
            {
                string raw = File.ReadAllText(AppStoragePath, Encoding.UTF8);
                return SimpleJson.ParseObject(raw);
            }
            catch
            {
                return new JsonObject();
            }
        }

        public static void WriteAppStorageAtomic(JsonObject data)
        {
            string parent = Path.GetDirectoryName(AppStoragePath);
            if (!string.IsNullOrEmpty(parent))
                Directory.CreateDirectory(parent);

            string tmp = Path.Combine(parent, ".app_storage." + Guid.NewGuid().ToString("N") + ".tmp");
            try
            {
                File.WriteAllText(tmp, SimpleJson.Serialize(data), new UTF8Encoding(false));
                Win32Native.AtomicReplaceFile(tmp, AppStoragePath);
            }
            catch
            {
                try { if (File.Exists(tmp)) File.Delete(tmp); } catch { }
                throw;
            }
        }

        public static void GetCurrentAccount(out string username, out string isGcpTos, out bool hasToken)
        {
            JsonObject data = ReadAppStorage();
            username = data.GetString("agy.onboarding.lastLoginUsername", "");
            string tos = data.GetString("agy.onboarding.lastLoginIsGcpTos", "false");
            isGcpTos = string.IsNullOrEmpty(tos) ? "false" : tos;
            hasToken = Win32Native.HasKeyringToken();
        }

        public static List<BackupItem> ListBackups()
        {
            EnsureBackupRoot();
            List<BackupItem> items = new List<BackupItem>();
            string[] dirs = Directory.GetDirectories(BackupRoot);
            Array.Sort(dirs, (a, b) => string.Compare(Path.GetFileName(a), Path.GetFileName(b), StringComparison.OrdinalIgnoreCase));

            for (int i = 0; i < dirs.Length; i++)
            {
                string dir = dirs[i];
                string name = Path.GetFileName(dir);
                string metaPath = Path.Combine(dir, "meta.json");
                string username = "";
                string savedAt = "";
                if (File.Exists(metaPath))
                {
                    try
                    {
                        JsonObject meta = SimpleJson.ParseObject(File.ReadAllText(metaPath, Encoding.UTF8));
                        username = meta.GetString("username", "");
                        savedAt = meta.GetString("saved_at", "");
                    }
                    catch { }
                }

                string tokPath = Path.Combine(dir, "token");
                bool hasTok = File.Exists(tokPath) && new FileInfo(tokPath).Length > 0;

                items.Add(new BackupItem
                {
                    Name = name,
                    Username = username,
                    SavedAt = savedAt,
                    HasToken = hasTok,
                    DirPath = dir
                });
            }
            return items;
        }

        public static string FindBackupByUsername(string username)
        {
            if (string.IsNullOrEmpty(username)) return null;
            List<BackupItem> items = ListBackups();
            for (int i = 0; i < items.Count; i++)
            {
                if (string.Equals(items[i].Username, username, StringComparison.Ordinal))
                    return items[i].Name;
            }
            return null;
        }

        private static string FindActiveCredScopePath()
        {
            if (File.Exists(CredScopePrimary)) return CredScopePrimary;
            if (File.Exists(CredScopeSecondary)) return CredScopeSecondary;
            return null;
        }

        public static bool BackupCurrent(string targetName, out string message, out bool nothingLoggedIn)
        {
            nothingLoggedIn = false;
            EnsureBackupRoot();

            string username, isGcpTos;
            bool tokPresent;
            GetCurrentAccount(out username, out isGcpTos, out tokPresent);

            if (!tokPresent && string.IsNullOrEmpty(username))
            {
                nothingLoggedIn = true;
                message = "No active account is currently logged in.";
                return false;
            }

            if (string.IsNullOrEmpty(targetName))
            {
                string existing = FindBackupByUsername(username);
                if (!string.IsNullOrEmpty(existing))
                    targetName = existing;
                else if (!string.IsNullOrEmpty(username))
                    targetName = username;
                else
                    targetName = "account-" + DateTime.Now.ToString("yyyyMMdd-HHmmss", CultureInfo.InvariantCulture);
            }

            targetName = SanitizeName(targetName);
            string dest = Path.Combine(BackupRoot, targetName);
            Directory.CreateDirectory(dest);

            string tokPath = Path.Combine(dest, "token");
            if (tokPresent)
            {
                byte[] token = Win32Native.ReadKeyringToken();
                if (token == null || token.Length == 0)
                {
                    message = "Failed to read auth token from Windows Credential Manager.";
                    return false;
                }
                File.WriteAllBytes(tokPath, token);
            }
            else if (File.Exists(tokPath))
            {
                File.Delete(tokPath);
            }

            string scopeSrc = FindActiveCredScopePath();
            string scopeDest = Path.Combine(dest, "credential-user-scope");
            if (scopeSrc != null)
                File.Copy(scopeSrc, scopeDest, true);

            JsonObject meta = new JsonObject();
            meta.Set("username", username ?? "");
            meta.Set("is_gcp_tos", isGcpTos ?? "false");
            meta.Set("saved_at", DateTimeOffset.Now.ToString("yyyy-MM-ddTHH:mm:sszzz", CultureInfo.InvariantCulture));
            File.WriteAllText(Path.Combine(dest, "meta.json"), SimpleJson.Serialize(meta), new UTF8Encoding(false));

            message = string.IsNullOrEmpty(username)
                ? string.Format("Backed up '{0}'.", targetName)
                : string.Format("Backed up account '{0}' ({1}).", targetName, username);
            return true;
        }

        public static bool DoLogout(string backupName, bool stopAlreadyDone, out string message)
        {
            string username, isGcpTos;
            bool tokPresent;
            GetCurrentAccount(out username, out isGcpTos, out tokPresent);

            if (tokPresent || !string.IsNullOrEmpty(username))
            {
                string bMsg;
                bool nothing;
                if (!BackupCurrent(backupName, out bMsg, out nothing))
                {
                    message = bMsg;
                    return false;
                }
            }

            if (!stopAlreadyDone)
                StopApp();

            Win32Native.ClearKeyringToken();

            if (File.Exists(AppStoragePath))
            {
                JsonObject data = ReadAppStorage();
                data.Remove("agy.onboarding.lastLoginUsername");
                data.Remove("agy.onboarding.lastLoginIsGcpTos");
                WriteAppStorageAtomic(data);
            }

            try { if (File.Exists(CredScopePrimary)) File.Delete(CredScopePrimary); } catch { }
            try { if (File.Exists(CredScopeSecondary)) File.Delete(CredScopeSecondary); } catch { }

            message = "Current account backed up & logged out. Open Antigravity now to sign in.";
            return true;
        }

        public static bool DoSwitch(string targetName, bool stopAlreadyDone, out string message)
        {
            string clean = SanitizeName(targetName);
            string src = Path.Combine(BackupRoot, clean);
            if (!Directory.Exists(src))
            {
                message = string.Format("Backup '{0}' not found.", clean);
                return false;
            }

            string username, isGcpTos;
            bool tokPresent;
            GetCurrentAccount(out username, out isGcpTos, out tokPresent);

            if (tokPresent || !string.IsNullOrEmpty(username))
            {
                string bMsg;
                bool nothing;
                if (!BackupCurrent("", out bMsg, out nothing))
                {
                    message = bMsg;
                    return false;
                }
            }

            if (!stopAlreadyDone)
                StopApp();

            string tokFile = Path.Combine(src, "token");
            if (File.Exists(tokFile) && new FileInfo(tokFile).Length > 0)
            {
                byte[] tokBytes = File.ReadAllBytes(tokFile);
                if (!Win32Native.StoreKeyringToken(tokBytes))
                {
                    message = "Failed to store token into Windows Credential Manager.";
                    return false;
                }
            }
            else
            {
                Win32Native.ClearKeyringToken();
            }

            string metaFile = Path.Combine(src, "meta.json");
            if (File.Exists(metaFile) && File.Exists(AppStoragePath))
            {
                JsonObject meta = SimpleJson.ParseObject(File.ReadAllText(metaFile, Encoding.UTF8));
                string restoredUser = meta.GetString("username", "");
                string restoredTos = meta.GetString("is_gcp_tos", "false");
                JsonObject data = ReadAppStorage();
                if (!string.IsNullOrEmpty(restoredUser))
                {
                    data.Set("agy.onboarding.lastLoginUsername", restoredUser);
                    object prevTos = data.Get("agy.onboarding.lastLoginIsGcpTos");
                    if (prevTos is bool)
                        data.Set("agy.onboarding.lastLoginIsGcpTos", string.Equals(restoredTos, "true", StringComparison.OrdinalIgnoreCase));
                    else
                        data.Set("agy.onboarding.lastLoginIsGcpTos", restoredTos);
                }
                else
                {
                    data.Remove("agy.onboarding.lastLoginUsername");
                    data.Remove("agy.onboarding.lastLoginIsGcpTos");
                }
                WriteAppStorageAtomic(data);
            }

            string scopeFile = Path.Combine(src, "credential-user-scope");
            if (File.Exists(scopeFile))
            {
                string scopeParent = Path.GetDirectoryName(CredScopePrimary);
                if (!string.IsNullOrEmpty(scopeParent))
                    Directory.CreateDirectory(scopeParent);
                File.Copy(scopeFile, CredScopePrimary, true);

                string secParent = Path.GetDirectoryName(CredScopeSecondary);
                if (!string.IsNullOrEmpty(secParent) && Directory.Exists(secParent))
                    File.Copy(scopeFile, CredScopeSecondary, true);
            }
            else
            {
                try { if (File.Exists(CredScopePrimary)) File.Delete(CredScopePrimary); } catch { }
                try { if (File.Exists(CredScopeSecondary)) File.Delete(CredScopeSecondary); } catch { }
            }

            message = string.Format("Switched to '{0}' (previous account backed up). Open Antigravity now.", clean);
            return true;
        }

        public static bool ExportAccountsToDesktop(List<BackupItem> selectedBackups, out string message)
        {
            if (selectedBackups == null || selectedBackups.Count == 0)
            {
                message = "No accounts selected to back up.";
                return false;
            }

            Directory.CreateDirectory(DesktopDir);
            string zipName = "agy-accounts-backup-" + DateTime.Now.ToString("yyyyMMdd-HHmmss", CultureInfo.InvariantCulture) + ".zip";
            string zipPath = Path.Combine(DesktopDir, zipName);

            string[] allowed = new string[] { "meta.json", "token", "credential-user-scope" };
            using (FileStream fs = new FileStream(zipPath, FileMode.Create, FileAccess.Write, FileShare.None))
            using (ZipArchive zf = new ZipArchive(fs, ZipArchiveMode.Create))
            {
                for (int i = 0; i < selectedBackups.Count; i++)
                {
                    BackupItem item = selectedBackups[i];
                    for (int j = 0; j < allowed.Length; j++)
                    {
                        string fname = allowed[j];
                        string fpath = Path.Combine(item.DirPath, fname);
                        if (File.Exists(fpath))
                        {
                            ZipArchiveEntry entry = zf.CreateEntry(item.Name + "/" + fname, CompressionLevel.Optimal);
                            using (Stream es = entry.Open())
                            using (FileStream srcStream = File.OpenRead(fpath))
                            {
                                srcStream.CopyTo(es);
                            }
                        }
                    }
                }
            }

            message = string.Format("Backed up {0} account(s) to Desktop\\{1}.", selectedBackups.Count, zipName);
            return true;
        }

        public static bool ExportAllToDesktop(out string message)
        {
            string username, isGcpTos;
            bool tokPresent;
            GetCurrentAccount(out username, out isGcpTos, out tokPresent);
            if (!string.IsNullOrEmpty(username) && tokPresent)
            {
                string ignored;
                bool nothing;
                BackupCurrent("", out ignored, out nothing);
            }

            List<BackupItem> backups = ListBackups();
            if (backups.Count == 0)
            {
                message = "No accounts to back up.";
                return false;
            }

            return ExportAccountsToDesktop(backups, out message);
        }

        public static List<FileInfo> ListDesktopZips()
        {
            List<FileInfo> result = new List<FileInfo>();
            if (!Directory.Exists(DesktopDir)) return result;
            DirectoryInfo di = new DirectoryInfo(DesktopDir);
            FileInfo[] files = di.GetFiles("*.zip");
            result.AddRange(files);
            result.Sort((a, b) => b.LastWriteTimeUtc.CompareTo(a.LastWriteTimeUtc));
            return result;
        }

        public static bool RestoreFromZip(string zipPath, out string message)
        {
            if (!File.Exists(zipPath))
            {
                message = "File not found: " + Path.GetFileName(zipPath);
                return false;
            }

            HashSet<string> allowed = new HashSet<string>(StringComparer.Ordinal)
            {
                "meta.json", "token", "credential-user-scope"
            };
            Dictionary<string, Dictionary<string, byte[]>> grouped = new Dictionary<string, Dictionary<string, byte[]>>(StringComparer.Ordinal);

            try
            {
                using (FileStream fs = File.OpenRead(zipPath))
                using (ZipArchive zf = new ZipArchive(fs, ZipArchiveMode.Read))
                {
                    foreach (ZipArchiveEntry entry in zf.Entries)
                    {
                        string raw = entry.FullName.Replace('\\', '/');
                        if (string.IsNullOrEmpty(raw) || raw.EndsWith("/") || raw.StartsWith("/"))
                            continue;
                        string[] parts = raw.Split('/');
                        if (parts.Length != 2) continue;
                        if (parts[0] == "." || parts[0] == ".." || parts[1] == "." || parts[1] == "..")
                            continue;
                        if (!allowed.Contains(parts[1])) continue;

                        Dictionary<string, byte[]> files;
                        if (!grouped.TryGetValue(parts[0], out files))
                        {
                            files = new Dictionary<string, byte[]>(StringComparer.Ordinal);
                            grouped[parts[0]] = files;
                        }
                        using (Stream s = entry.Open())
                        using (MemoryStream ms = new MemoryStream())
                        {
                            s.CopyTo(ms);
                            files[parts[1]] = ms.ToArray();
                        }
                    }
                }
            }
            catch (InvalidDataException)
            {
                message = string.Format("'{0}' is not a valid zip file.", Path.GetFileName(zipPath));
                return false;
            }
            catch (Exception ex)
            {
                message = "Failed to read zip: " + ex.Message;
                return false;
            }

            List<KeyValuePair<string, Dictionary<string, byte[]>>> valid = new List<KeyValuePair<string, Dictionary<string, byte[]>>>();
            foreach (var kv in grouped)
            {
                if (kv.Value.ContainsKey("meta.json") || kv.Value.ContainsKey("token"))
                    valid.Add(kv);
            }

            string zname = Path.GetFileName(zipPath);
            if (valid.Count == 0)
            {
                message = string.Format("No account backups found in '{0}'.", zname);
                return false;
            }

            EnsureBackupRoot();
            int added = 0, skipped = 0;

            for (int i = 0; i < valid.Count; i++)
            {
                string name = SanitizeName(valid[i].Key);
                Dictionary<string, byte[]> files = valid[i].Value;
                string existingByEmail = null;

                byte[] metaBytes;
                if (files.TryGetValue("meta.json", out metaBytes))
                {
                    try
                    {
                        JsonObject meta = SimpleJson.ParseObject(Encoding.UTF8.GetString(metaBytes));
                        existingByEmail = FindBackupByUsername(meta.GetString("username", ""));
                    }
                    catch { }
                }

                string dest = Path.Combine(BackupRoot, name);
                if (Directory.Exists(dest) || !string.IsNullOrEmpty(existingByEmail))
                {
                    skipped++;
                    continue;
                }

                Directory.CreateDirectory(dest);
                foreach (var fkv in files)
                    File.WriteAllBytes(Path.Combine(dest, fkv.Key), fkv.Value);
                added++;
            }

            if (added == 0)
                message = string.Format("All {0} account(s) in '{1}' already exist (nothing deleted).", skipped, zname);
            else if (skipped > 0)
                message = string.Format("Restored {0} account(s) from '{1}' ({2} already existed).", added, zname, skipped);
            else
                message = string.Format("Restored {0} account(s) from '{1}'.", added, zname);
            return true;
        }
    }

    #endregion

    #region Flicker-Free Console Screen Buffer & Interactive TUI

    internal struct Cell
    {
        public char Ch;
        public ConsoleColor Fg;
        public ConsoleColor Bg;
    }

    internal sealed class ScreenBuffer
    {
        public int Width { get; private set; }
        public int Height { get; private set; }

        private Cell[,] _cur;
        private Cell[,] _prev;
        private readonly ConsoleColor _defaultFg;
        private readonly ConsoleColor _defaultBg;

        public ScreenBuffer(ConsoleColor defaultFg, ConsoleColor defaultBg)
        {
            _defaultFg = defaultFg;
            _defaultBg = defaultBg;
            SyncSize(true);
        }

        public void SyncSize(bool forceFullRedraw)
        {
            int w = Math.Max(40, SafeWindowWidth());
            int h = Math.Max(14, SafeWindowHeight());
            if (_cur == null || w != Width || h != Height || forceFullRedraw)
            {
                Width = w;
                Height = h;
                _cur = new Cell[h, w];
                _prev = null;
                try { Console.Clear(); } catch { }
            }
            ClearCurrent();
        }

        private static int SafeWindowWidth()
        {
            try { return Console.WindowWidth; } catch { return 90; }
        }

        private static int SafeWindowHeight()
        {
            try { return Console.WindowHeight; } catch { return 26; }
        }

        public void ClearCurrent()
        {
            for (int y = 0; y < Height; y++)
            {
                for (int x = 0; x < Width; x++)
                {
                    _cur[y, x].Ch = ' ';
                    _cur[y, x].Fg = _defaultFg;
                    _cur[y, x].Bg = _defaultBg;
                }
            }
        }

        public void Write(int y, int x, string text, ConsoleColor fg, ConsoleColor bg)
        {
            if (text == null || y < 0 || y >= Height || x >= Width) return;
            int start = 0;
            if (x < 0)
            {
                start = -x;
                x = 0;
            }
            int limit = Width - 1; // avoid bottom-right scroll cell
            for (int i = start; i < text.Length && x < limit; i++, x++)
            {
                char ch = text[i];
                if (ch < ' ') ch = ' ';
                _cur[y, x].Ch = ch;
                _cur[y, x].Fg = fg;
                _cur[y, x].Bg = bg;
            }
        }

        public void DrawBox(int y, int x, int h, int w, ConsoleColor borderFg, ConsoleColor fillBg)
        {
            for (int row = 0; row < h; row++)
            {
                int py = y + row;
                if (py < 0 || py >= Height) continue;
                for (int col = 0; col < w; col++)
                {
                    int px = x + col;
                    if (px < 0 || px >= Width - 1) continue;
                    char ch = ' ';
                    if (row == 0 && col == 0) ch = '┌';
                    else if (row == 0 && col == w - 1) ch = '┐';
                    else if (row == h - 1 && col == 0) ch = '└';
                    else if (row == h - 1 && col == w - 1) ch = '┘';
                    else if (row == 0 || row == h - 1) ch = '─';
                    else if (col == 0 || col == w - 1) ch = '│';
                    _cur[py, px].Ch = ch;
                    _cur[py, px].Fg = borderFg;
                    _cur[py, px].Bg = fillBg;
                }
            }
        }

        public void Flush()
        {
            StringBuilder run = new StringBuilder(Width);
            for (int y = 0; y < Height; y++)
            {
                int maxCol = Width - 1;
                int x = 0;
                while (x < maxCol)
                {
                    if (_prev != null &&
                        _cur[y, x].Ch == _prev[y, x].Ch &&
                        _cur[y, x].Fg == _prev[y, x].Fg &&
                        _cur[y, x].Bg == _prev[y, x].Bg)
                    {
                        x++;
                        continue;
                    }

                    int runStart = x;
                    ConsoleColor fg = _cur[y, x].Fg;
                    ConsoleColor bg = _cur[y, x].Bg;
                    run.Length = 0;

                    while (x < maxCol && _cur[y, x].Fg == fg && _cur[y, x].Bg == bg)
                    {
                        if (_prev != null &&
                            _cur[y, x].Ch == _prev[y, x].Ch &&
                            _cur[y, x].Fg == _prev[y, x].Fg &&
                            _cur[y, x].Bg == _prev[y, x].Bg)
                        {
                            // stop run if 3+ unchanged cells follow
                            if (x + 2 < maxCol &&
                                _cur[y, x + 1].Ch == _prev[y, x + 1].Ch && _cur[y, x + 1].Fg == _prev[y, x + 1].Fg && _cur[y, x + 1].Bg == _prev[y, x + 1].Bg &&
                                _cur[y, x + 2].Ch == _prev[y, x + 2].Ch && _cur[y, x + 2].Fg == _prev[y, x + 2].Fg && _cur[y, x + 2].Bg == _prev[y, x + 2].Bg)
                            {
                                break;
                            }
                        }
                        run.Append(_cur[y, x].Ch);
                        x++;
                    }

                    try
                    {
                        Console.SetCursorPosition(runStart, y);
                        Console.ForegroundColor = fg;
                        Console.BackgroundColor = bg;
                        Console.Write(run.ToString());
                    }
                    catch { }
                }
            }

            if (_prev == null || _prev.GetLength(0) != Height || _prev.GetLength(1) != Width)
                _prev = new Cell[Height, Width];
            Array.Copy(_cur, _prev, _cur.Length);
        }
    }

    internal static class ConsoleTui
    {
        private static readonly string[] Actions = new string[]
        {
            "Switch", "New Account", "Rename", "Delete", "Backup", "Restore", "Quit"
        };

        public static string Run()
        {
            Encoding origOut = Console.OutputEncoding;
            ConsoleColor origFg = Console.ForegroundColor;
            ConsoleColor origBg = Console.BackgroundColor;
            bool origCtrlC = false;
            try { origCtrlC = Console.TreatControlCAsInput; } catch { }
            string origTitle = null;
            try { origTitle = Console.Title; } catch { }

            ConsoleColor bg = ConsoleColor.Black;
            try
            {
                // Preserve user's terminal background color if valid
                bg = origBg;
            }
            catch { }

            try
            {
                Console.OutputEncoding = new UTF8Encoding(false);
                try { Console.CursorVisible = false; } catch { }
                try { Console.TreatControlCAsInput = true; } catch { }
                try { Console.Title = "Antigravity Account Manager (agy-acc)"; } catch { }

                ScreenBuffer screen = new ScreenBuffer(ConsoleColor.Gray, bg);
                int selectedIdx = 0;
                int actionIdx = 0;
                string statusMsg = "Use Up/Down to select account, Left/Right to pick action, Enter to run.";
                bool statusOk = true;

                while (true)
                {
                    string username, isGcpTos;
                    bool tokPresent;
                    AccountService.GetCurrentAccount(out username, out isGcpTos, out tokPresent);
                    if (!string.IsNullOrEmpty(username) && tokPresent && AccountService.FindBackupByUsername(username) == null)
                    {
                        string ignored;
                        bool nothing;
                        AccountService.BackupCurrent("", out ignored, out nothing);
                    }

                    List<BackupItem> backups = AccountService.ListBackups();
                    if (backups.Count > 0)
                        selectedIdx = Math.Max(0, Math.Min(selectedIdx, backups.Count - 1));
                    else
                        selectedIdx = 0;

                    bool running = AccountService.IsAppRunning();

                    RenderBaseScreen(screen, bg, username, tokPresent, running, backups, selectedIdx, actionIdx, statusMsg, statusOk);
                    screen.Flush();

                    ConsoleKeyInfo? keyOpt = WaitKeyOrTimeout(2000, screen);
                    if (!keyOpt.HasValue)
                        continue;

                    ConsoleKeyInfo key = keyOpt.Value;
                    if ((key.Modifiers & ConsoleModifiers.Control) != 0 && key.Key == ConsoleKey.C)
                        continue; // Ignore Ctrl+C just like Linux TUI

                    if (key.Key == ConsoleKey.Escape || key.KeyChar == 'q' || key.KeyChar == 'Q')
                        return null;

                    if (key.Key == ConsoleKey.UpArrow || key.KeyChar == 'k')
                    {
                        if (backups.Count > 0)
                            selectedIdx = (selectedIdx - 1 + backups.Count) % backups.Count;
                    }
                    else if (key.Key == ConsoleKey.DownArrow || key.KeyChar == 'j')
                    {
                        if (backups.Count > 0)
                            selectedIdx = (selectedIdx + 1) % backups.Count;
                    }
                    else if (key.Key == ConsoleKey.LeftArrow || key.KeyChar == 'h' ||
                             (key.Key == ConsoleKey.Tab && (key.Modifiers & ConsoleModifiers.Shift) != 0))
                    {
                        actionIdx = (actionIdx - 1 + Actions.Length) % Actions.Length;
                    }
                    else if (key.Key == ConsoleKey.RightArrow || key.KeyChar == 'l' || key.Key == ConsoleKey.Tab)
                    {
                        actionIdx = (actionIdx + 1) % Actions.Length;
                    }
                    else
                    {
                        string chosen = null;
                        if (key.Key == ConsoleKey.Enter)
                            chosen = Actions[actionIdx];
                        else if (key.KeyChar == 'n' || key.KeyChar == 'N')
                            chosen = "New Account";
                        else if (key.KeyChar == 'b' || key.KeyChar == 'B')
                            chosen = "Backup";
                        else if (key.KeyChar == 'o' || key.KeyChar == 'O')
                            chosen = "Restore";
                        else if (key.KeyChar == 'r' || key.KeyChar == 'R')
                            chosen = "Rename";
                        else if (key.KeyChar == 'd' || key.KeyChar == 'D')
                            chosen = "Delete";

                        if (chosen == "Quit")
                            return null;

                        if (chosen == "Switch")
                        {
                            if (backups.Count == 0)
                            {
                                statusMsg = "No backups available to switch to.";
                                statusOk = false;
                                continue;
                            }
                            BackupItem targetItem = backups[selectedIdx];
                            string target = targetItem.Name;
                            if (!string.IsNullOrEmpty(username) && string.Equals(targetItem.Username, username, StringComparison.Ordinal))
                            {
                                statusMsg = string.Format("'{0}' is already the active account.", target);
                                statusOk = false;
                                continue;
                            }
                            string prompt = string.Format("Back up current account & switch to '{0}'?", target);
                            if (running) prompt += " (Closes Antigravity)";
                            if (ShowConfirmModal(screen, bg, () => RenderBaseScreen(screen, bg, username, tokPresent, running, backups, selectedIdx, actionIdx, statusMsg, statusOk), "Switch Account", prompt, true))
                            {
                                statusOk = AccountService.DoSwitch(target, false, out statusMsg);
                                if (statusOk)
                                    return statusMsg;
                            }
                        }
                        else if (chosen == "New Account")
                        {
                            string prompt = "Back up current account and log out?";
                            if (running) prompt += " (Closes Antigravity)";
                            if (ShowConfirmModal(screen, bg, () => RenderBaseScreen(screen, bg, username, tokPresent, running, backups, selectedIdx, actionIdx, statusMsg, statusOk), "New Account", prompt, true))
                            {
                                statusOk = AccountService.DoLogout("", false, out statusMsg);
                            }
                        }
                        else if (chosen == "Backup")
                        {
                            if (!string.IsNullOrEmpty(username) && tokPresent)
                            {
                                string ignored;
                                bool nothing;
                                AccountService.BackupCurrent("", out ignored, out nothing);
                            }
                            backups = AccountService.ListBackups();
                            if (backups.Count == 0)
                            {
                                statusMsg = "No accounts to back up.";
                                statusOk = false;
                                continue;
                            }
                            List<BackupItem> pickedAccounts = ShowBackupPickerModal(
                                screen,
                                bg,
                                () => RenderBaseScreen(screen, bg, username, tokPresent, running, backups, selectedIdx, actionIdx, statusMsg, statusOk),
                                backups,
                                username);
                            if (pickedAccounts != null)
                            {
                                statusOk = AccountService.ExportAccountsToDesktop(pickedAccounts, out statusMsg);
                            }
                        }
                        else if (chosen == "Restore")
                        {
                            List<FileInfo> zips = AccountService.ListDesktopZips();
                            if (zips.Count == 0)
                            {
                                statusMsg = "No .zip files found on Desktop.";
                                statusOk = false;
                                continue;
                            }
                            FileInfo picked = ShowZipPickerModal(screen, bg, () => RenderBaseScreen(screen, bg, username, tokPresent, running, backups, selectedIdx, actionIdx, statusMsg, statusOk), zips);
                            if (picked != null)
                            {
                                statusOk = AccountService.RestoreFromZip(picked.FullName, out statusMsg);
                            }
                        }
                        else if (chosen == "Rename")
                        {
                            if (backups.Count == 0)
                            {
                                statusMsg = "No backup selected to rename.";
                                statusOk = false;
                                continue;
                            }
                            string oldName = backups[selectedIdx].Name;
                            string newRaw = ShowInputModal(screen, bg, () => RenderBaseScreen(screen, bg, username, tokPresent, running, backups, selectedIdx, actionIdx, statusMsg, statusOk), "Rename Backup", string.Format("New name for '{0}':", oldName), oldName);
                            if (!string.IsNullOrEmpty(newRaw))
                            {
                                string newClean = AccountService.SanitizeName(newRaw);
                                if (string.Equals(newClean, oldName, StringComparison.Ordinal))
                                {
                                    statusMsg = "Name unchanged.";
                                    statusOk = true;
                                }
                                else if (Directory.Exists(Path.Combine(AccountService.BackupRoot, newClean)))
                                {
                                    statusMsg = string.Format("Backup '{0}' already exists.", newClean);
                                    statusOk = false;
                                }
                                else
                                {
                                    try
                                    {
                                        Directory.Move(Path.Combine(AccountService.BackupRoot, oldName), Path.Combine(AccountService.BackupRoot, newClean));
                                        statusMsg = string.Format("Renamed '{0}' -> '{1}'.", oldName, newClean);
                                        statusOk = true;
                                    }
                                    catch (Exception ex)
                                    {
                                        statusMsg = "Rename failed: " + ex.Message;
                                        statusOk = false;
                                    }
                                }
                            }
                        }
                        else if (chosen == "Delete")
                        {
                            if (backups.Count == 0)
                            {
                                statusMsg = "No backup selected to delete.";
                                statusOk = false;
                                continue;
                            }
                            string target = backups[selectedIdx].Name;
                            if (ShowConfirmModal(screen, bg, () => RenderBaseScreen(screen, bg, username, tokPresent, running, backups, selectedIdx, actionIdx, statusMsg, statusOk), "Delete Backup", string.Format("Delete backup '{0}' permanently?", target), false))
                            {
                                try
                                {
                                    Directory.Delete(Path.Combine(AccountService.BackupRoot, target), true);
                                    statusMsg = string.Format("Deleted backup '{0}'.", target);
                                    statusOk = true;
                                }
                                catch (Exception ex)
                                {
                                    statusMsg = "Delete failed: " + ex.Message;
                                    statusOk = false;
                                }
                            }
                        }
                    }
                }
            }
            finally
            {
                try { Console.ForegroundColor = origFg; Console.BackgroundColor = origBg; } catch { }
                try { Console.Clear(); } catch { }
                try { Console.CursorVisible = true; } catch { }
                try { Console.TreatControlCAsInput = origCtrlC; } catch { }
                try { Console.OutputEncoding = origOut; } catch { }
                if (origTitle != null) { try { Console.Title = origTitle; } catch { } }
            }
        }

        private static ConsoleKeyInfo? WaitKeyOrTimeout(int timeoutMs, ScreenBuffer screen)
        {
            int elapsed = 0;
            int w = screen.Width, h = screen.Height;
            while (elapsed < timeoutMs)
            {
                if (Console.KeyAvailable)
                    return Console.ReadKey(true);

                try
                {
                    if (Console.WindowWidth != w || Console.WindowHeight != h)
                        return null;
                }
                catch { }

                Thread.Sleep(40);
                elapsed += 40;
            }
            return null;
        }

        private static void RenderBaseScreen(
            ScreenBuffer screen,
            ConsoleColor bg,
            string username,
            bool tokPresent,
            bool running,
            List<BackupItem> backups,
            int selectedIdx,
            int actionIdx,
            string statusMsg,
            bool statusOk)
        {
            screen.SyncSize(false);
            int w = screen.Width;
            int h = screen.Height;

            screen.Write(0, 2, "Antigravity Account Manager", ConsoleColor.Cyan, bg);
            screen.Write(1, 2, new string('-', Math.Max(10, w - 4)), ConsoleColor.DarkGray, bg);

            if (!string.IsNullOrEmpty(username))
            {
                string authLabel = tokPresent ? "authenticated" : "no keyring token";
                ConsoleColor authColor = tokPresent ? ConsoleColor.Green : ConsoleColor.Yellow;
                screen.Write(2, 2, "Active Account : ", ConsoleColor.White, bg);
                screen.Write(2, 19, username, ConsoleColor.Green, bg);
                screen.Write(2, 20 + username.Length, "(" + authLabel + ")", authColor, bg);
            }
            else if (tokPresent)
            {
                screen.Write(2, 2, "Active Account : (token present, unknown email)", ConsoleColor.Yellow, bg);
            }
            else
            {
                screen.Write(2, 2, "Active Account : Not logged in", ConsoleColor.Yellow, bg);
            }

            string stateTxt = running ? "Running" : "Stopped";
            ConsoleColor stateCol = running ? ConsoleColor.Green : ConsoleColor.Gray;
            screen.Write(3, 2, "App State      : ", ConsoleColor.White, bg);
            screen.Write(3, 19, stateTxt, stateCol, bg);

            screen.Write(5, 2, "Actions:", ConsoleColor.Cyan, bg);
            int ax = 11;
            for (int i = 0; i < Actions.Length; i++)
            {
                string label = " " + Actions[i] + " ";
                string pill = "[" + label + "]";
                if (ax + pill.Length < w - 1)
                {
                    if (i == actionIdx)
                        screen.Write(5, ax, pill, ConsoleColor.Black, ConsoleColor.Cyan);
                    else
                        screen.Write(5, ax, pill, ConsoleColor.White, bg);
                    ax += pill.Length + 1;
                }
            }

            string currentAction = (actionIdx >= 0 && actionIdx < Actions.Length) ? Actions[actionIdx] : "";
            bool hideAccounts = (currentAction == "Backup" || currentAction == "Restore");

            int listTop = 7;
            if (hideAccounts)
            {
                string hint = currentAction == "Backup"
                    ? "Press Enter to select accounts to export to a Desktop zip."
                    : "Press Enter to choose a Desktop backup zip to restore.";
                screen.Write(listTop, 2, hint, ConsoleColor.Gray, bg);
            }
            else
            {
                screen.Write(listTop, 2, string.Format("Backup Accounts ({0}):", backups.Count), ConsoleColor.Cyan, bg);
                int listStartY = listTop + 1;
                int maxRows = Math.Max(1, h - listStartY - 4);

                if (backups.Count == 0)
                {
                    screen.Write(listStartY + 1, 4, "(No backup accounts yet. Select 'New Account' to save current and add a new one.)", ConsoleColor.Yellow, bg);
                }
                else
                {
                    int scroll = 0;
                    if (selectedIdx >= maxRows)
                        scroll = selectedIdx - maxRows + 1;

                    int visibleCount = Math.Min(maxRows, backups.Count - scroll);
                    for (int row = 0; row < visibleCount; row++)
                    {
                        int actualIdx = scroll + row;
                        int y = listStartY + row;
                        BackupItem item = backups[actualIdx];
                        bool isSel = actualIdx == selectedIdx;
                        bool isActive = !string.IsNullOrEmpty(username) && string.Equals(item.Username, username, StringComparison.Ordinal);

                        string marker = isActive ? "*" : " ";
                        string pointer = isSel ? ">" : " ";
                        string savedShort = "";
                        if (!string.IsNullOrEmpty(item.SavedAt))
                        {
                            savedShort = item.SavedAt.Length >= 16 ? item.SavedAt.Substring(0, 16).Replace('T', ' ') : item.SavedAt;
                        }
                        string emailExtra = (!string.IsNullOrEmpty(item.Username) && !string.Equals(item.Username, item.Name, StringComparison.OrdinalIgnoreCase))
                            ? " [" + item.Username + "]"
                            : "";
                        string activeTag = isActive ? " [ACTIVE]" : "";
                        string line = string.Format(" {0} {1} {2,2}) {3}{4}{5}", pointer, marker, actualIdx + 1, item.Name, emailExtra, activeTag);
                        if (!string.IsNullOrEmpty(savedShort))
                        {
                            if (line.Length < 54)
                                line = line.PadRight(54);
                            line = line + " (" + savedShort + ")";
                        }

                        if (isSel)
                        {
                            ConsoleColor selBg = isActive ? ConsoleColor.Green : ConsoleColor.Cyan;
                            screen.Write(y, 2, line, ConsoleColor.Black, selBg);
                        }
                        else if (isActive)
                        {
                            screen.Write(y, 2, line, ConsoleColor.Green, bg);
                        }
                        else
                        {
                            screen.Write(y, 2, line, ConsoleColor.White, bg);
                        }
                    }
                }
            }

            screen.Write(h - 3, 2, new string('-', Math.Max(10, w - 4)), ConsoleColor.DarkGray, bg);
            screen.Write(h - 2, 2, statusMsg, statusOk ? ConsoleColor.Green : ConsoleColor.Red, bg);
            screen.Write(h - 1, 2, "Arrows: Navigate   Enter: Run   n: New   b: Backup   o: Restore   r: Rename   d: Delete   q: Quit", ConsoleColor.Gray, bg);
        }

        private static bool ShowConfirmModal(ScreenBuffer screen, ConsoleColor bg, Action renderUnderlay, string title, string message, bool defaultYes)
        {
            int choice = defaultYes ? 0 : 1;
            while (true)
            {
                renderUnderlay();
                int w = screen.Width, h = screen.Height;
                int mw = Math.Min(Math.Max(Math.Max(message.Length + 6, title.Length + 6), 42), Math.Max(26, w - 4));
                int mh = 7;
                int my = Math.Max(0, (h - mh) / 2);
                int mx = Math.Max(0, (w - mw) / 2);

                screen.DrawBox(my, mx, mh, mw, ConsoleColor.Cyan, bg);
                screen.Write(my, mx + 2, " " + title + " ", ConsoleColor.Cyan, bg);
                string msgClip = message.Length > mw - 6 ? message.Substring(0, mw - 6) : message;
                screen.Write(my + 2, mx + 3, msgClip, ConsoleColor.White, bg);

                int btnY = my + 4;
                int yesX = mx + mw / 2 - 10;
                int noX = mx + mw / 2 + 2;

                if (choice == 0)
                    screen.Write(btnY, yesX, " [ Yes ] ", ConsoleColor.Black, ConsoleColor.Green);
                else
                    screen.Write(btnY, yesX, " [ Yes ] ", ConsoleColor.Green, bg);

                if (choice == 1)
                    screen.Write(btnY, noX, " [ No ] ", ConsoleColor.Black, ConsoleColor.Red);
                else
                    screen.Write(btnY, noX, " [ No ] ", ConsoleColor.Red, bg);

                screen.Flush();

                ConsoleKeyInfo? keyOpt = WaitKeyOrTimeout(500, screen);
                if (!keyOpt.HasValue) continue;
                ConsoleKeyInfo key = keyOpt.Value;

                if (key.Key == ConsoleKey.LeftArrow || key.Key == ConsoleKey.RightArrow || key.Key == ConsoleKey.Tab || key.KeyChar == 'h' || key.KeyChar == 'l')
                    choice = 1 - choice;
                else if (key.KeyChar == 'y' || key.KeyChar == 'Y')
                    return true;
                else if (key.KeyChar == 'n' || key.KeyChar == 'N' || key.Key == ConsoleKey.Escape)
                    return false;
                else if (key.Key == ConsoleKey.Enter)
                    return choice == 0;
            }
        }

        private static string ShowInputModal(ScreenBuffer screen, ConsoleColor bg, Action renderUnderlay, string title, string prompt, string initial)
        {
            StringBuilder buf = new StringBuilder(initial ?? "");
            try
            {
                while (true)
                {
                    renderUnderlay();
                    int w = screen.Width, h = screen.Height;
                    int mw = Math.Min(Math.Max(Math.Max(prompt.Length + 6, title.Length + 6), 52), Math.Max(28, w - 4));
                    int mh = 8;
                    int my = Math.Max(0, (h - mh) / 2);
                    int mx = Math.Max(0, (w - mw) / 2);

                    screen.DrawBox(my, mx, mh, mw, ConsoleColor.Cyan, bg);
                    screen.Write(my, mx + 2, " " + title + " ", ConsoleColor.Cyan, bg);
                    string pClip = prompt.Length > mw - 6 ? prompt.Substring(0, mw - 6) : prompt;
                    screen.Write(my + 2, mx + 3, pClip, ConsoleColor.White, bg);

                    int fieldW = Math.Max(4, mw - 6);
                    string text = buf.ToString();
                    string display = text.Length > fieldW - 1 ? text.Substring(text.Length - (fieldW - 1)) : text;
                    screen.Write(my + 4, mx + 3, (display + "_").PadRight(fieldW), ConsoleColor.Yellow, ConsoleColor.DarkBlue);
                    screen.Write(my + 6, mx + 3, "Enter: Confirm   Esc: Cancel", ConsoleColor.Gray, bg);

                    screen.Flush();

                    ConsoleKeyInfo? keyOpt = WaitKeyOrTimeout(500, screen);
                    if (!keyOpt.HasValue) continue;
                    ConsoleKeyInfo key = keyOpt.Value;

                    if (key.Key == ConsoleKey.Escape)
                        return null;
                    if (key.Key == ConsoleKey.Enter)
                        return buf.ToString().Trim();
                    if (key.Key == ConsoleKey.Backspace)
                    {
                        if (buf.Length > 0) buf.Length--;
                    }
                    else if (key.KeyChar >= 32 && key.KeyChar != 127)
                    {
                        buf.Append(key.KeyChar);
                    }
                }
            }
            finally
            {
                try { Console.CursorVisible = false; } catch { }
            }
        }

        private static List<BackupItem> ShowBackupPickerModal(
            ScreenBuffer screen,
            ConsoleColor bg,
            Action renderUnderlay,
            List<BackupItem> backups,
            string activeUsername)
        {
            bool[] isChecked = new bool[backups.Count];

            int idx = 0;
            string warnMsg = null;

            while (true)
            {
                renderUnderlay();
                int w = screen.Width, h = screen.Height;
                int mw = Math.Min(Math.Max(74, w - 8), Math.Max(38, w - 4));
                int maxVisible = Math.Min(backups.Count, Math.Max(3, h - 10));
                int mh = maxVisible + 6;
                int my = Math.Max(0, (h - mh) / 2);
                int mx = Math.Max(0, (w - mw) / 2);

                screen.DrawBox(my, mx, mh, mw, ConsoleColor.Cyan, bg);
                screen.Write(my, mx + 2, " Backup Accounts to Desktop Zip ", ConsoleColor.Cyan, bg);

                int selCount = 0;
                for (int i = 0; i < isChecked.Length; i++)
                    if (isChecked[i]) selCount++;

                if (!string.IsNullOrEmpty(warnMsg))
                {
                    string wClip = warnMsg.Length > mw - 4 ? warnMsg.Substring(0, mw - 4) : warnMsg;
                    screen.Write(my + 1, mx + 2, wClip, ConsoleColor.Red, bg);
                }
                else
                {
                    string subtitle = string.Format("Select accounts to include ({0}/{1} selected):", selCount, backups.Count);
                    if (subtitle.Length > mw - 4) subtitle = subtitle.Substring(0, mw - 4);
                    screen.Write(my + 1, mx + 2, subtitle, ConsoleColor.Gray, bg);
                }

                int scroll = 0;
                if (idx >= maxVisible)
                    scroll = idx - maxVisible + 1;

                for (int row = 0; row < maxVisible && scroll + row < backups.Count; row++)
                {
                    int actual = scroll + row;
                    BackupItem item = backups[actual];
                    bool isSel = actual == idx;
                    bool chk = isChecked[actual];
                    bool isActive = !string.IsNullOrEmpty(activeUsername) && string.Equals(item.Username, activeUsername, StringComparison.Ordinal);

                    string mark = chk ? "[x]" : "[ ]";
                    string pointer = isSel ? ">" : " ";
                    string emailExtra = (!string.IsNullOrEmpty(item.Username) && !string.Equals(item.Username, item.Name, StringComparison.OrdinalIgnoreCase))
                        ? " [" + item.Username + "]"
                        : "";
                    string activeTag = isActive ? " [ACTIVE]" : "";
                    string savedShort = (!string.IsNullOrEmpty(item.SavedAt) && item.SavedAt.Length >= 16)
                        ? item.SavedAt.Substring(0, 16).Replace('T', ' ')
                        : (item.SavedAt ?? "");

                    string label = string.Format(" {0} {1} {2,2}) {3}{4}{5}", pointer, mark, actual + 1, item.Name, emailExtra, activeTag);
                    string line;
                    if (!string.IsNullOrEmpty(savedShort) && mw >= 58)
                    {
                        string metaStr = "(" + savedShort + ")";
                        int padWidth = Math.Max(20, mw - metaStr.Length - 5);
                        if (label.Length > padWidth)
                            label = label.Substring(0, padWidth - 1) + "~";
                        line = label.PadRight(padWidth) + " " + metaStr;
                    }
                    else
                    {
                        int maxLine = Math.Max(10, mw - 4);
                        line = label.Length > maxLine ? label.Substring(0, maxLine - 1) + "~" : label.PadRight(maxLine);
                    }

                    if (isSel)
                    {
                        ConsoleColor selBg = chk ? ConsoleColor.Green : ConsoleColor.Cyan;
                        screen.Write(my + 3 + row, mx + 2, line, ConsoleColor.Black, selBg);
                    }
                    else if (chk)
                    {
                        screen.Write(my + 3 + row, mx + 2, line, isActive ? ConsoleColor.Green : ConsoleColor.White, bg);
                    }
                    else
                    {
                        screen.Write(my + 3 + row, mx + 2, line, ConsoleColor.DarkGray, bg);
                    }
                }

                string footer = "Space: Toggle   a: All/None   Up/Down: Move   Enter: Backup   Esc: Cancel";
                if (footer.Length > mw - 4) footer = "Space:Toggle  a:All  Enter:Backup  Esc:Cancel";
                screen.Write(my + mh - 2, mx + 2, footer, ConsoleColor.Gray, bg);
                screen.Flush();

                ConsoleKeyInfo? keyOpt = WaitKeyOrTimeout(500, screen);
                if (!keyOpt.HasValue) continue;
                ConsoleKeyInfo key = keyOpt.Value;

                if (key.Key == ConsoleKey.Escape || key.KeyChar == 'q' || key.KeyChar == 'Q')
                    return null;
                if (key.Key == ConsoleKey.UpArrow || key.KeyChar == 'k')
                {
                    idx = (idx - 1 + backups.Count) % backups.Count;
                    warnMsg = null;
                }
                else if (key.Key == ConsoleKey.DownArrow || key.KeyChar == 'j')
                {
                    idx = (idx + 1) % backups.Count;
                    warnMsg = null;
                }
                else if (key.Key == ConsoleKey.Spacebar || key.KeyChar == ' ' || key.KeyChar == 'x' || key.KeyChar == 'X')
                {
                    isChecked[idx] = !isChecked[idx];
                    warnMsg = null;
                }
                else if (key.KeyChar == 'a' || key.KeyChar == 'A')
                {
                    bool allChecked = true;
                    for (int i = 0; i < isChecked.Length; i++)
                    {
                        if (!isChecked[i]) { allChecked = false; break; }
                    }
                    bool nextState = !allChecked;
                    for (int i = 0; i < isChecked.Length; i++)
                        isChecked[i] = nextState;
                    warnMsg = null;
                }
                else if (key.Key == ConsoleKey.Enter)
                {
                    List<BackupItem> chosen = new List<BackupItem>();
                    for (int i = 0; i < backups.Count; i++)
                    {
                        if (isChecked[i])
                            chosen.Add(backups[i]);
                    }
                    if (chosen.Count == 0)
                        warnMsg = "Select at least one account (Space to toggle, Esc to cancel).";
                    else
                        return chosen;
                }
            }
        }

        private static FileInfo ShowZipPickerModal(ScreenBuffer screen, ConsoleColor bg, Action renderUnderlay, List<FileInfo> zipFiles)
        {
            int idx = 0;
            while (true)
            {
                renderUnderlay();
                int w = screen.Width, h = screen.Height;
                int mw = Math.Min(Math.Max(64, w - 8), Math.Max(36, w - 4));
                int maxVisible = Math.Min(zipFiles.Count, Math.Max(3, h - 10));
                int mh = maxVisible + 6;
                int my = Math.Max(0, (h - mh) / 2);
                int mx = Math.Max(0, (w - mw) / 2);

                screen.DrawBox(my, mx, mh, mw, ConsoleColor.Cyan, bg);
                screen.Write(my, mx + 2, " Restore from Desktop Zip ", ConsoleColor.Cyan, bg);
                screen.Write(my + 1, mx + 2, "Select a zip file (existing accounts are kept):", ConsoleColor.Gray, bg);

                int scroll = 0;
                if (idx >= maxVisible)
                    scroll = idx - maxVisible + 1;

                for (int row = 0; row < maxVisible && scroll + row < zipFiles.Count; row++)
                {
                    int actual = scroll + row;
                    FileInfo zp = zipFiles[actual];
                    string mtime = zp.LastWriteTime.ToString("yyyy-MM-dd HH:mm", CultureInfo.InvariantCulture);
                    long sizeKb = Math.Max(1L, zp.Length / 1024L);
                    string label = string.Format(" {0} {1}", actual == idx ? ">" : " ", zp.Name);
                    string metaStr = string.Format("({0} KB, {1})", sizeKb, mtime);
                    int padWidth = Math.Max(18, mw - metaStr.Length - 5);
                    if (label.Length > padWidth)
                        label = label.Substring(0, padWidth - 1) + "~";
                    string line = label.PadRight(padWidth) + " " + metaStr;

                    if (actual == idx)
                        screen.Write(my + 3 + row, mx + 2, line, ConsoleColor.Black, ConsoleColor.Cyan);
                    else
                        screen.Write(my + 3 + row, mx + 2, line, ConsoleColor.White, bg);
                }

                screen.Write(my + mh - 2, mx + 2, "Up/Down: Select   Enter: Restore   Esc: Cancel", ConsoleColor.Gray, bg);
                screen.Flush();

                ConsoleKeyInfo? keyOpt = WaitKeyOrTimeout(500, screen);
                if (!keyOpt.HasValue) continue;
                ConsoleKeyInfo key = keyOpt.Value;

                if (key.Key == ConsoleKey.Escape || key.KeyChar == 'q' || key.KeyChar == 'Q')
                    return null;
                if (key.Key == ConsoleKey.UpArrow || key.KeyChar == 'k')
                    idx = (idx - 1 + zipFiles.Count) % zipFiles.Count;
                else if (key.Key == ConsoleKey.DownArrow || key.KeyChar == 'j')
                    idx = (idx + 1) % zipFiles.Count;
                else if (key.Key == ConsoleKey.Enter)
                    return zipFiles[idx];
            }
        }
    }

    #endregion

    #region CLI Entrypoint

    internal static class Program
    {
        public static int Main(string[] rawArgs)
        {
            bool autoYes = false;
            List<string> args = new List<string>();
            for (int i = 0; i < rawArgs.Length; i++)
            {
                string a = rawArgs[i];
                if (a == "-y" || a == "--yes")
                    autoYes = true;
                else
                    args.Add(a);
            }

            string cmd = args.Count > 0 ? args[0].ToLowerInvariant() : "tui";

            switch (cmd)
            {
                case "tui":
                case "ui":
                {
                    string exitMsg = ConsoleTui.Run();
                    if (!string.IsNullOrEmpty(exitMsg))
                        WriteColoredLine(exitMsg, ConsoleColor.Green);
                    return 0;
                }

                case "status":
                case "ls":
                case "list":
                    PrintStatus();
                    return 0;

                case "backup":
                case "save":
                {
                    string name = args.Count >= 2 ? args[1] : "";
                    string msg;
                    bool nothing;
                    bool ok = AccountService.BackupCurrent(name, out msg, out nothing);
                    Console.WriteLine(msg);
                    return ok ? 0 : 1;
                }

                case "export":
                {
                    string msg;
                    bool ok = AccountService.ExportAllToDesktop(out msg);
                    Console.WriteLine(msg);
                    return ok ? 0 : 1;
                }

                case "restore":
                {
                    if (args.Count < 2)
                    {
                        Console.WriteLine("Usage: agy-acc restore <path-to-backup.zip>");
                        return 1;
                    }
                    string zp = args[1];
                    if (!File.Exists(zp))
                    {
                        string deskCandidate = Path.Combine(AccountService.DesktopDir, zp);
                        if (File.Exists(deskCandidate)) zp = deskCandidate;
                    }
                    string msg;
                    bool ok = AccountService.RestoreFromZip(zp, out msg);
                    Console.WriteLine(msg);
                    return ok ? 0 : 1;
                }

                case "new":
                case "logout":
                case "add":
                {
                    string backupName = args.Count >= 2 ? args[1] : "";
                    string username, isGcpTos;
                    bool tokPresent;
                    AccountService.GetCurrentAccount(out username, out isGcpTos, out tokPresent);

                    if (tokPresent || !string.IsNullOrEmpty(username))
                    {
                        string bMsg;
                        bool nothing;
                        if (!AccountService.BackupCurrent(backupName, out bMsg, out nothing))
                        {
                            Console.WriteLine(bMsg);
                            return 1;
                        }
                        Console.WriteLine(bMsg);
                    }
                    else
                    {
                        Console.WriteLine("No active account to back up; proceeding to clear state.");
                    }

                    if (!CliStopApp(autoYes))
                        return 1;

                    string msg;
                    if (!AccountService.DoLogout(backupName, true, out msg))
                    {
                        Console.WriteLine(msg);
                        return 1;
                    }
                    Console.WriteLine("Logged out of Antigravity (previous account backed up). You can open Antigravity now.");
                    return 0;
                }

                case "switch":
                case "use":
                case "sw":
                {
                    string target = "";
                    if (args.Count >= 2)
                    {
                        target = args[1];
                    }
                    else
                    {
                        List<BackupItem> backups = AccountService.ListBackups();
                        if (backups.Count == 0)
                        {
                            Console.WriteLine("No backup accounts found.");
                            return 1;
                        }
                        PrintStatus();
                        Console.WriteLine();
                        Console.Write("Select backup number or name to switch to: ");
                        target = Console.ReadLine();
                        if (string.IsNullOrWhiteSpace(target))
                        {
                            Console.WriteLine("Aborted.");
                            return 1;
                        }
                        target = target.Trim();
                    }

                    int num;
                    if (int.TryParse(target, NumberStyles.None, CultureInfo.InvariantCulture, out num))
                    {
                        List<BackupItem> backups = AccountService.ListBackups();
                        if (num >= 1 && num <= backups.Count)
                            target = backups[num - 1].Name;
                        else
                        {
                            Console.WriteLine(string.Format("Error: invalid selection '{0}'.", target));
                            return 1;
                        }
                    }

                    target = AccountService.SanitizeName(target);
                    string src = Path.Combine(AccountService.BackupRoot, target);
                    if (!Directory.Exists(src))
                    {
                        Console.WriteLine(string.Format("Error: backup '{0}' not found.", target));
                        return 1;
                    }

                    string activeUser, tos;
                    bool tok;
                    AccountService.GetCurrentAccount(out activeUser, out tos, out tok);

                    string targetUser = "";
                    string metaPath = Path.Combine(src, "meta.json");
                    if (File.Exists(metaPath))
                    {
                        try { targetUser = SimpleJson.ParseObject(File.ReadAllText(metaPath, Encoding.UTF8)).GetString("username", ""); }
                        catch { }
                    }

                    if (!string.IsNullOrEmpty(activeUser) && string.Equals(targetUser, activeUser, StringComparison.Ordinal))
                    {
                        Console.WriteLine(string.Format("Account '{0}' ({1}) is already active.", target, activeUser));
                        return 1;
                    }

                    if (tok || !string.IsNullOrEmpty(activeUser))
                    {
                        string bMsg;
                        bool nothing;
                        if (!AccountService.BackupCurrent("", out bMsg, out nothing))
                        {
                            Console.WriteLine(bMsg);
                            return 1;
                        }
                        Console.WriteLine(bMsg);
                    }

                    if (!CliStopApp(autoYes))
                        return 1;

                    string swMsg;
                    if (!AccountService.DoSwitch(target, true, out swMsg))
                    {
                        Console.WriteLine("Error: " + swMsg);
                        return 1;
                    }
                    Console.WriteLine(string.Format("Switched to account '{0}' (previous account backed up). You can open Antigravity now.", target));
                    return 0;
                }

                case "rename":
                case "mv":
                {
                    if (args.Count < 3)
                    {
                        Console.WriteLine("Usage: agy-acc rename <old-name> <new-name>");
                        return 1;
                    }
                    string oldName = AccountService.SanitizeName(args[1]);
                    string newName = AccountService.SanitizeName(args[2]);
                    string oldDir = Path.Combine(AccountService.BackupRoot, oldName);
                    string newDir = Path.Combine(AccountService.BackupRoot, newName);
                    if (!Directory.Exists(oldDir))
                    {
                        Console.WriteLine(string.Format("Error: backup '{0}' not found.", oldName));
                        return 1;
                    }
                    if (Directory.Exists(newDir) || File.Exists(newDir))
                    {
                        Console.WriteLine(string.Format("Error: backup '{0}' already exists.", newName));
                        return 1;
                    }
                    Directory.Move(oldDir, newDir);
                    Console.WriteLine(string.Format("Renamed '{0}' -> '{1}'.", oldName, newName));
                    return 0;
                }

                case "delete":
                case "rm":
                case "remove":
                {
                    if (args.Count < 2)
                    {
                        Console.WriteLine("Usage: agy-acc delete <name>");
                        return 1;
                    }
                    string target = AccountService.SanitizeName(args[1]);
                    string dir = Path.Combine(AccountService.BackupRoot, target);
                    if (!Directory.Exists(dir))
                    {
                        Console.WriteLine(string.Format("Error: backup '{0}' not found.", target));
                        return 1;
                    }
                    if (!autoYes)
                    {
                        Console.Write(string.Format("Delete backup '{0}'? [y/N] ", target));
                        string ans = Console.ReadLine() ?? "";
                        if (!ans.Trim().StartsWith("y", StringComparison.OrdinalIgnoreCase))
                        {
                            Console.WriteLine("Aborted.");
                            return 1;
                        }
                    }
                    Directory.Delete(dir, true);
                    Console.WriteLine(string.Format("Deleted backup '{0}'.", target));
                    return 0;
                }

                case "--complete-names":
                {
                    List<BackupItem> items = AccountService.ListBackups();
                    for (int i = 0; i < items.Count; i++)
                        Console.WriteLine(items[i].Name);
                    return 0;
                }

                case "uninstall":
                case "--uninstall":
                    return RunUninstall(autoYes);

                case "help":
                case "-h":
                case "--help":
                    PrintHelp();
                    return 0;

                default:
                    Console.WriteLine(string.Format("Unknown command: '{0}'. Run 'agy-acc help' for usage.", cmd));
                    return 1;
            }
        }

        private static bool CliStopApp(bool autoYes)
        {
            if (!AccountService.IsAppRunning())
                return true;

            if (!autoYes)
            {
                Console.Write("Antigravity is running and needs to close. Close it now? [y/N] ");
                string confirm = Console.ReadLine() ?? "";
                if (!confirm.Trim().StartsWith("y", StringComparison.OrdinalIgnoreCase))
                {
                    Console.WriteLine("Aborted.");
                    return false;
                }
            }

            Console.WriteLine("Closing Antigravity...");
            AccountService.StopApp();
            return true;
        }

        private static void PrintStatus()
        {
            string currentUser, isGcpTos;
            bool hasTok;
            AccountService.GetCurrentAccount(out currentUser, out isGcpTos, out hasTok);

            WriteColoredLine("Antigravity Account Status", ConsoleColor.Cyan);

            if (!string.IsNullOrEmpty(currentUser))
            {
                Console.Write("  Active account : ");
                WriteColored(currentUser, ConsoleColor.Green);
                if (hasTok)
                    Console.WriteLine(" (authenticated)");
                else
                    WriteColoredLine(" (no keyring token)", ConsoleColor.Yellow);
            }
            else if (hasTok)
            {
                Console.WriteLine("  Active account : (unknown email, keyring token present)");
            }
            else
            {
                WriteColoredLine("  Active account : Not logged in", ConsoleColor.Yellow);
            }

            Console.WriteLine("  App state      : " + (AccountService.IsAppRunning() ? "Running" : "Stopped"));

            if (!string.IsNullOrEmpty(currentUser) && hasTok && AccountService.FindBackupByUsername(currentUser) == null)
            {
                string ignored;
                bool nothing;
                AccountService.BackupCurrent("", out ignored, out nothing);
            }

            Console.WriteLine();
            WriteColoredLine(string.Format("Backup Accounts ({0})", AccountService.BackupRoot), ConsoleColor.Cyan);

            List<BackupItem> backups = AccountService.ListBackups();
            if (backups.Count == 0)
            {
                Console.WriteLine("  (none)");
            }
            else
            {
                for (int i = 0; i < backups.Count; i++)
                {
                    BackupItem item = backups[i];
                    string saved = "";
                    if (!string.IsNullOrEmpty(item.SavedAt))
                        saved = item.SavedAt.Length >= 16 ? item.SavedAt.Substring(0, 16).Replace('T', ' ') : item.SavedAt;

                    bool isActive = !string.IsNullOrEmpty(currentUser) && string.Equals(item.Username, currentUser, StringComparison.Ordinal);
                    string marker = isActive ? "*" : " ";
                    Console.Write(string.Format("  {0} {1,2}) {2,-32}", marker, i + 1, item.Name));

                    if (!string.IsNullOrEmpty(item.Username) && !string.Equals(item.Username, item.Name, StringComparison.OrdinalIgnoreCase))
                        Console.Write(string.Format(" [{0}]", item.Username));

                    if (isActive)
                        WriteColored(" [ACTIVE]", ConsoleColor.Green);

                    if (!string.IsNullOrEmpty(saved))
                        WriteColored(string.Format("  ({0})", saved), ConsoleColor.DarkGray);

                    Console.WriteLine();
                }
            }
        }

        private static void PrintHelp()
        {
            Console.WriteLine("Usage: agy-acc [command] [options]");
            Console.WriteLine();
            Console.WriteLine("Commands:");
            Console.WriteLine("  (no args), tui          Launch interactive terminal UI (default)");
            Console.WriteLine("  status, ls              Show active account and list backups");
            Console.WriteLine("  backup [name]           Back up the current account (defaults to email)");
            Console.WriteLine("  new [backup-name]       Back up current account and log out for a new login");
            Console.WriteLine("  switch [name|number]    Back up current account and switch to a backup");
            Console.WriteLine("  export                  Export all backup accounts to a .zip on Desktop");
            Console.WriteLine("  restore <zip>           Restore backup accounts from a .zip file");
            Console.WriteLine("  rename <old> <new>      Rename a backup");
            Console.WriteLine("  delete <name>           Delete a backup");
            Console.WriteLine("  uninstall               Uninstall agy-acc (keeps saved backups)");
            Console.WriteLine("  help                    Show this help");
            Console.WriteLine();
            Console.WriteLine("Flags:");
            Console.WriteLine("  -y, --yes               Skip confirmation prompts");
        }

        private static int RunUninstall(bool autoYes)
        {
            string installDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "agy-acc");
            if (!autoYes)
            {
                Console.Write("Uninstall agy-acc from Windows? (Saved backups are kept) [y/N] ");
                string ans = Console.ReadLine() ?? "";
                if (!ans.Trim().StartsWith("y", StringComparison.OrdinalIgnoreCase))
                {
                    Console.WriteLine("Aborted.");
                    return 1;
                }
            }

            // Remove shortcuts
            string deskLnk = Path.Combine(AccountService.DesktopDir, "agy-acc.lnk");
            string startLnk = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), "agy-acc.lnk");
            try { if (File.Exists(deskLnk)) File.Delete(deskLnk); } catch { }
            try { if (File.Exists(startLnk)) File.Delete(startLnk); } catch { }

            // Remove from User PATH
            try
            {
                string userPath = Environment.GetEnvironmentVariable("Path", EnvironmentVariableTarget.User) ?? "";
                string[] parts = userPath.Split(new char[] { ';' }, StringSplitOptions.RemoveEmptyEntries);
                List<string> kept = new List<string>();
                for (int i = 0; i < parts.Length; i++)
                {
                    if (!string.Equals(parts[i].TrimEnd('\\'), installDir.TrimEnd('\\'), StringComparison.OrdinalIgnoreCase))
                        kept.Add(parts[i]);
                }
                Environment.SetEnvironmentVariable("Path", string.Join(";", kept.ToArray()), EnvironmentVariableTarget.User);
                Win32Native.BroadcastEnvChange();
            }
            catch { }

            // Remove Uninstall registry entry
            try
            {
                Registry.CurrentUser.DeleteSubKeyTree(@"Software\Microsoft\Windows\CurrentVersion\Uninstall\agy-acc", false);
            }
            catch { }

            // Clean up PowerShell profile snippet if present
            try
            {
                string docs = Environment.GetFolderPath(Environment.SpecialFolder.MyDocuments);
                string[] profiles = new string[]
                {
                    Path.Combine(docs, @"WindowsPowerShell\Microsoft.PowerShell_profile.ps1"),
                    Path.Combine(docs, @"PowerShell\Microsoft.PowerShell_profile.ps1")
                };
                for (int i = 0; i < profiles.Length; i++)
                {
                    if (File.Exists(profiles[i]))
                    {
                        string content = File.ReadAllText(profiles[i], Encoding.UTF8);
                        string cleaned = Regex.Replace(
                            content,
                            @"\r?\n# >>> agy-acc completion >>>[\s\S]*?# <<< agy-acc completion <<<\r?\n?",
                            "",
                            RegexOptions.CultureInvariant);
                        if (!string.Equals(content, cleaned, StringComparison.Ordinal))
                            File.WriteAllText(profiles[i], cleaned, new UTF8Encoding(true));
                    }
                }
            }
            catch { }

            // Schedule self-deletion after process exits via cmd.exe
            if (Directory.Exists(installDir))
            {
                try
                {
                    ProcessStartInfo psi = new ProcessStartInfo("cmd.exe",
                        string.Format("/C ping 127.0.0.1 -n 2 > nul & rmdir /S /Q \"{0}\"", installDir));
                    psi.CreateNoWindow = true;
                    psi.UseShellExecute = false;
                    Process.Start(psi);
                }
                catch { }
            }

            Console.WriteLine("Uninstalled agy-acc.");
            Console.WriteLine("Note: Your saved backups in " + AccountService.BackupRoot + " were kept.");
            return 0;
        }

        private static void WriteColored(string text, ConsoleColor color)
        {
            ConsoleColor prev = Console.ForegroundColor;
            Console.ForegroundColor = color;
            Console.Write(text);
            Console.ForegroundColor = prev;
        }

        private static void WriteColoredLine(string text, ConsoleColor color)
        {
            WriteColored(text, color);
            Console.WriteLine();
        }
    }

    #endregion
}
