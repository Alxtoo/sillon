# Read-only observation of the owned search scenario; never generates desktop input.
Add-Type -ReferencedAssemblies UIAutomationClient,UIAutomationTypes,WindowsBase @'
using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Automation;
public sealed class SearchInputTrace {
 [StructLayout(LayoutKind.Sequential)] struct LastInput { public uint size, tick; }
 [DllImport("user32.dll")] static extern bool GetLastInputInfo(ref LastInput info);
 [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
 [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
 readonly Thread thread;
 volatile bool stop;
 public int ExternalSamples { get; private set; }
 public string Error { get; private set; }
 public static uint LastInputTick() {
  var input = new LastInput { size = (uint)Marshal.SizeOf(typeof(LastInput)) };
  if (!GetLastInputInfo(ref input)) throw new InvalidOperationException("GetLastInputInfo failed");
  return input.tick;
 }
 public static bool ForeignInput(uint before, uint after, bool ownedBefore, bool ownedNow) {
  return before != after && (ownedBefore || ownedNow);
 }
 public SearchInputTrace(IntPtr window, int process, string path) {
  thread = new Thread(() => {
   try {
    using (var log = new StreamWriter(path)) {
     log.AutoFlush = true;
     log.WriteLine("utc\tlast_input_tick\tforeground_hwnd\tforeground_pid\towned_foreground\texternal_input\tsearch_value\tread_error");
     uint previous = 0; bool ownedBefore = false, first = true;
     var root = AutomationElement.FromHandle(window);
     do {
      var input = new LastInput { size = (uint)Marshal.SizeOf(typeof(LastInput)) };
      if (!GetLastInputInfo(ref input)) throw new InvalidOperationException("GetLastInputInfo failed");
      var foreground = GetForegroundWindow(); uint owner;
      GetWindowThreadProcessId(foreground, out owner);
      bool owned = owner == process;
      bool external = !first && ForeignInput(previous, input.tick, ownedBefore, owned);
      if (external) ExternalSamples++;
      string value = "", error = "";
      try {
       var edit = root.FindFirst(TreeScope.Descendants, new AndCondition(
        new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.Edit),
        new PropertyCondition(AutomationElement.NameProperty, "Search YouTube Music")));
       if (edit == null) error = "search field absent";
       else value = ((ValuePattern)edit.GetCurrentPattern(ValuePattern.Pattern)).Current.Value;
      } catch (Exception e) { error = e.GetType().Name + ": " + e.Message; }
      log.WriteLine(string.Join("\t", new object[] { DateTime.UtcNow.ToString("o"), input.tick,
       foreground.ToInt64(), owner, owned, external, Escape(value), Escape(error) }));
      previous = input.tick; ownedBefore = owned; first = false;
      if (!stop) Thread.Sleep(50);
     } while (!stop);
    }
   } catch (Exception e) { Error = e.ToString(); }
  });
  thread.IsBackground = true;
  thread.Start();
 }
 static string Escape(string s) { return s.Replace("\\", "\\\\").Replace("\t", "\\t").Replace("\r", "\\r").Replace("\n", "\\n"); }
 public void Stop() {
  stop = true;
  if (!thread.Join(5000)) throw new InvalidOperationException("Search input trace did not stop");
  if (Error != null) throw new InvalidOperationException(Error);
 }
}
'@
# Deterministic checks include UIA-only activity, other applications, and tick wrap.
if([SearchInputTrace]::ForeignInput(10,10,$true,$true) -or
   [SearchInputTrace]::ForeignInput(10,11,$false,$false) -or
   -not [SearchInputTrace]::ForeignInput(10,11,$true,$true) -or
   -not [SearchInputTrace]::ForeignInput([uint32]::MaxValue,0,$true,$false)) {
 throw 'Search input classifier self-check failed'
}
