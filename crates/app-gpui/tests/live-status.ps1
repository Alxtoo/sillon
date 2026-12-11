# .NET Framework's UIA facade predates live-region identifiers; read the native property.
Add-Type -ReferencedAssemblies UIAutomationClient,UIAutomationTypes @'
using System;
using System.Collections.Concurrent;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Windows.Automation;
public static class LiveStatus {
 [DllImport("UIAutomationCore.dll")] static extern int UiaGetPropertyValue(IntPtr node,int property,[MarshalAs(UnmanagedType.Struct)] out object value);
 static AutomationEvent liveEvent;
 static AutomationElement root;
 static AutomationEventHandler handler;
 public static readonly ConcurrentQueue<string> Events = new ConcurrentQueue<string>();
 public static int Setting(AutomationElement element) {
  var handle=(SafeHandle)typeof(AutomationElement).GetField("_hnode",BindingFlags.Instance|BindingFlags.NonPublic).GetValue(element);
  object value; Marshal.ThrowExceptionForHR(UiaGetPropertyValue(handle.DangerousGetHandle(),30135,out value));
  GC.KeepAlive(element);
  return Convert.ToInt32(value);
 }
 public static string Start(AutomationElement ownedRoot) {
  try {
   var register=typeof(AutomationEvent).GetMethod("Register",BindingFlags.Static|BindingFlags.NonPublic);
   liveEvent=(AutomationEvent)register.Invoke(null,new object[]{Enum.ToObject(register.GetParameters()[0].ParameterType,20024),"LiveRegionChanged"});
   root=ownedRoot;
   handler=(sender,args)=> { try {Events.Enqueue(((AutomationElement)sender).Current.Name);} catch {Events.Enqueue("event from retired node");} };
   Automation.AddAutomationEventHandler(liveEvent,root,TreeScope.Subtree,handler);
   return "listening";
  } catch(Exception e) {return "unavailable: "+e.GetBaseException().Message;}
 }
 public static void Stop() { if(root!=null && handler!=null) { try {Automation.RemoveAutomationEventHandler(liveEvent,root,handler);} catch {} } }
}
'@
function Assert-LiveStatus($node,[int]$expected) {
 if($null -eq $node){throw 'Missing live status node'}
 $value=[LiveStatus]::Setting($node)
 @{name=$node.Current.Name;live_setting=$value;expected=$expected}|ConvertTo-Json -Compress|Add-Content "$profile\live-settings.jsonl"
 if($value -ne $expected){throw "LiveSetting $value; expected $expected"}
}
