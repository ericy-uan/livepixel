// Optional integration test. All typed characters go to this test form. No game or player is launched.
// This test starts a disposable copy of LivePixel and temporarily moves the pointer.
using System;
using System.Runtime.InteropServices;
using System.Diagnostics;
using System.Threading;
using System.Drawing;
using System.IO;
using System.Collections.Generic;
using System.Text;
using System.Windows.Forms;

public class InputProbe : Form {
    delegate bool EnumCallback(IntPtr w,IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumCallback callback,IntPtr arg);
    [DllImport("user32.dll",CharSet=CharSet.Unicode)]static extern int GetClassName(IntPtr w,StringBuilder s,int n);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h,out int pid);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h,out Bounds box);
    [DllImport("user32.dll")] static extern bool GetWindowDisplayAffinity(IntPtr h,out uint affinity);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr h,int m,IntPtr a,IntPtr b);
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern IntPtr FindWindowEx(IntPtr p,IntPtr a,string cls,string title);
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern bool SetWindowText(IntPtr h,string text);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(Point p);
    [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr h,int which);
    [DllImport("user32.dll")] static extern void mouse_event(uint flags,uint x,uint y,uint data,UIntPtr extra);
    [DllImport("user32.dll")] static extern void keybd_event(byte key,byte scan,uint flags,UIntPtr extra);
    [DllImport("user32.dll")] static extern short GetAsyncKeyState(int key);
    [DllImport("user32.dll")] static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll")] static extern bool GetLastInputInfo(ref LastInput i);
    [DllImport("user32.dll")] static extern uint GetClipboardSequenceNumber();
    [StructLayout(LayoutKind.Sequential)] struct Bounds{ public int l,t,r,b; public int Width{get{return r-l;}} public int Height{get{return b-t;}}}
    [StructLayout(LayoutKind.Sequential)] struct LastInput{public uint size, tick;}
    const string overlay="LivePixel.Overlay.1", pill="LivePixel.Fill.Pill";
    TextBox edit=new TextBox(); Button other=new Button(); Process island;
    int down,up;
    string dir;
    IntPtr view;
    protected override void WndProc(ref Message msg) {
        if(msg.Msg==0x20b){down++; msg.Result=(IntPtr)1;return;}
        if(msg.Msg==0x20c){up++; msg.Result=(IntPtr)1;return;}
        base.WndProc(ref msg);
    }
    static void Check(bool ok,string desc){if(!ok)throw new Exception("FAIL "+desc);Console.WriteLine("PASS "+desc);}
    static void Pump(int duration){var t=Stopwatch.StartNew();do{Application.DoEvents();Thread.Sleep(5);}while(t.ElapsedMilliseconds<duration);}
    void Own(){if(GetForegroundWindow()!=Handle)throw new Exception("Foreground changed. Stopped synthetic input.");}
    void Mouse(uint f,uint d){
        Own();var p=Cursor.Position;var h=WindowFromPoint(p);
        if(h!=Handle && GetAncestor(h,2)!=Handle)throw new Exception("Pointer left the probe. Stopped mouse input.");
        mouse_event(f,0,0,d,UIntPtr.Zero);Pump(46);
    }
    void Key(byte key,bool release){if(!release)Own();keybd_event(key,(byte)(key==0xa1?0x36:key==0xa0?0x2a:0),release?2u:0u,UIntPtr.Zero);Pump(30);}
    void Tap(byte key){Key(key,false);Key(key,true);}
    void TypeKeys(string keys){foreach(char c in keys)Tap((byte)c);Pump(60);}
    List<IntPtr> Find(string cls,bool visible){
        var list=new List<IntPtr>();EnumWindows(delegate(IntPtr w,IntPtr p){
            int id;GetWindowThreadProcessId(w,out id);
            if(id!=island.Id || (visible&&!IsWindowVisible(w)))return true;
            var s=new StringBuilder(120);GetClassName(w,s,s.Capacity);if(s.ToString()==cls)list.Add(w);return true;
        },IntPtr.Zero);return list;
    }
    IntPtr First(string cls){var found=Find(cls,true);return found.Count>0?found[0]:IntPtr.Zero;}
    Bounds Rect(IntPtr h){Bounds r;GetWindowRect(h,out r);return r;}
    bool Circle(){foreach(var v in Find(overlay,true)){var b=Rect(v);if(b.Width==b.Height && b.Width>=240){uint a;Check(GetWindowDisplayAffinity(v,out a)&&a==0,"radial capture allowed");return true;}}return false;}
    void Prefs(bool blocked){
        File.WriteAllText(Path.Combine(dir,"LivePixel.settings.json"),"{\"taskbar\":false,\"motion\":false,\"codex\":false,\"preferred\":[[\"yxq\",\"优先区\"]],\"exclusions\":"+
            (blocked?"[[\"radial\",\"LivePixelInputProbe.exe\"],[\"key:Ctrl+F23\",\"LivePixelInputProbe.exe\"]]":"[]")+"}",new UTF8Encoding(false));
        if(view!=IntPtr.Zero){PostMessageW(view,0x8000+75,IntPtr.Zero,IntPtr.Zero);Pump(300);}
    }
    void Band(){
        Own();var r=Rect(view);int x=(r.l+r.r)/2;
        Cursor.Position=new Point(x,r.t);Pump(270);
        r=Rect(view);Check(r.Width>=1130 && r.Height>=220,"top pixel opens band");
        double scale=r.Width/1140.0;var packed=new IntPtr(((int)(45*scale)<<16)+(int)(24*scale));
        PostMessageW(view,513,IntPtr.Zero,packed);PostMessageW(view,514,IntPtr.Zero,packed);Pump(185);
        Cursor.Position=PointToScreen(new Point(300,181));Pump(160);
    }
    void Probe(string binary){
        dir=Path.Combine(Path.GetDirectoryName(Application.ExecutablePath),"fixture-"+Process.GetCurrentProcess().Id);
        Directory.CreateDirectory(dir);File.Copy(binary,Path.Combine(dir,"LivePixel.exe"));
        File.WriteAllText(Path.Combine(dir,"LivePixel.actions.txt"),"Sample\tfill:sample\ncaptures\nclipboard\nexplorer.exe\ncalc.exe\nnotifications\nms-settings:sound\nms-settings:display\n",new UTF8Encoding(false));
        File.WriteAllText(Path.Combine(dir,"LivePixel.shortcuts.txt"),"trigger=XButton2\n[wheel]\nFill = fill:sample\nSecond = fill:sample\n[hotkeys]\nCtrl+F23 = text:M | wait:120 | text:N\n",new UTF8Encoding(false));
        Prefs(true);
        var start=new ProcessStartInfo(Path.Combine(dir,"LivePixel.exe")){UseShellExecute=false,WorkingDirectory=dir};
        start.EnvironmentVariables["LIVEPIXEL_TEST"]="1";start.EnvironmentVariables["OPENCAPTURE_HOME"]=dir;start.EnvironmentVariables["LIVEPIXEL_CAPTURE_DATA"]=dir;
        island=Process.Start(start);
        Pump(1150);
        foreach(var w in Find(overlay,true)){var r=Rect(w);if(r.l>0 && r.t==0)view=w;}
        Check(view!=IntPtr.Zero,"live LivePixel exists at top centre");
        StartPosition=FormStartPosition.CenterScreen;Text="LivePixel input check";ClientSize=new Size(480,232);
        edit.SetBounds(20,50,440,35);edit.Font=new Font("Segoe UI",14);
        other.Text="Input check in progress";other.SetBounds(20,110,240,35);
        Controls.AddRange(new Control[]{edit,other});TopMost=true;Show();Activate();SetForegroundWindow(Handle);edit.Focus();Pump(240);
        Own();
        Point neutral=PointToScreen(new Point(300,190));
        Cursor.Position=neutral;Pump(55);
        Mouse(128,2);Pump(100);Check(!Circle(),"excluded radial shortcut does not open");Mouse(256,2);
        Check(down==1 && up==1,"foreground app receives both Forward events");
        edit.Text="";
        Key(17,false);Tap(134);Key(17,true);Pump(245);
        Check(edit.Text=="","excluded Ctrl+F23 passes without macro");
        Prefs(false);
        Key(17,false);Tap(134);Key(17,true);Pump(330);
        Check(edit.Text=="MN","enabled timed shortcut runs both steps");
        edit.Text="left right";edit.Select(5,5);
        uint clipboard=GetClipboardSequenceNumber();
        Band();var prompt=First("LivePixel.Fill.Editor");
        Check(prompt!=IntPtr.Zero,"first activation asks for custom text");
        var text=FindWindowEx(prompt,IntPtr.Zero,"EDIT",null);
        Check(text!=IntPtr.Zero&&SetWindowText(text,"sample 中"),"set a reusable value in native editor");
        PostMessageW(text,256,(IntPtr)13,IntPtr.Zero);Pump(650);
        Check(edit.Text=="left sample 中","immediate selection replacement");
        Check(GetClipboardSequenceNumber()==clipboard,"clipboard unchanged");
        Activate();edit.Focus();edit.Select(0,0);Cursor.Position=neutral;Pump(70);
        Mouse(128,2);Pump(80);Check(Circle(),"enabled Forward opens circular menu");
        Cursor.Position=new Point(neutral.X,neutral.Y-280);Pump(100);Own();mouse_event(256,0,0,2,UIntPtr.Zero);Pump(400);
        Check(edit.Text=="sample 中left sample 中","radial release outside wheel inserts at caret");
        Cursor.Position=neutral;Pump(50);Mouse(128,2);Pump(80);
        Cursor.Position=new Point(neutral.X+100,neutral.Y);Pump(85);
        Cursor.Position=neutral;Pump(70);Own();mouse_event(256,0,0,2,UIntPtr.Zero);Pump(280);
        Check(edit.Text=="sample 中left sample 中"&&!Circle(),"return to centre cancels");
        edit.Text="";other.Focus();Pump(90);Band();var ph=First(pill);Check(ph!=IntPtr.Zero,"cursor pill shown outside an edit");
        var before=Rect(ph);Cursor.Position=PointToScreen(new Point(334,198));Pump(130);
        Check(Rect(ph).l!=before.l,"pill follows pointer");
        Key(27,false);Pump(70);Key(27,true);Pump(110);
        Check(First(pill)==IntPtr.Zero,"Escape cancels");
        Band();Mouse(8,0);Mouse(16,0);Pump(200);Check(First(pill)==IntPtr.Zero,"right click cancels");
        other.Focus();Band();Cursor.Position=edit.PointToScreen(new Point(40,10));Pump(50);
        Mouse(2,0);Mouse(4,0);Pump(410);
        Check(First(pill)==IntPtr.Zero&&edit.Text=="sample 中","clicking a field fills once");
        edit.Text="";edit.Focus();Tap(20);Pump(120);TypeKeys("YXQ");Pump(370);
        Check(First("LivePixel.Pinyin.Candidates")!=IntPtr.Zero,"Pinyin candidates near caret");
        Tap(32);Pump(120);Check(edit.Text=="优先区","Space commits preferred yxq");
        TypeKeys("Y");Tap(49);Pump(120);Check(edit.Text=="优先区优先区","prefix priority and number selection");
        edit.Text="";TypeKeys("ABC");Tap(13);Pump(120);
        Check(edit.Text=="abc","Enter keeps raw letters");
        TypeKeys("ZZ");Tap(27);Pump(100);Check(edit.Text=="abc","Escape cancels Pinyin");
        Key(160,false);Tap(65);Key(160,true);Pump(80);
        Key(160,false);Key(161,false);Tap(66);Key(161,true);Key(160,true);Pump(80);
        Check(edit.Text=="abcaB","one Shift lowercase and both Shift uppercase");
        Tap(188);Pump(90);Check(edit.Text=="abcaB，","Chinese punctuation");Tap(20);Pump(90);
        Check(!Control.IsKeyLocked(Keys.CapsLock),"no native Caps Lock change");
    }
    [STAThread] public static int Main(string[] args){
        SetProcessDpiAwarenessContext((IntPtr)(-4));
        Application.EnableVisualStyles();
        var initial=Cursor.Position;var prev=GetForegroundWindow();
        if(Control.IsKeyLocked(Keys.CapsLock)||Control.ModifierKeys!=Keys.None||Control.MouseButtons!=MouseButtons.None)return 3;
        if(args.Length<1)return 2;
        using(var f=new InputProbe()){
            try { f.Probe(args[0]);return 0;}
            catch(Exception ex){Console.WriteLine(ex);return 1;}
            finally{
                if(f.island!=null&&!f.island.HasExited){
                    foreach(var w in f.Find("LivePixel.Fill.Editor",true))PostMessageW(w,16,IntPtr.Zero,IntPtr.Zero);
                    foreach(var w in f.Find(overlay,false))PostMessageW(w,16,IntPtr.Zero,IntPtr.Zero);
                    f.island.WaitForExit(2400);
                }
                if(GetForegroundWindow()==f.Handle){Cursor.Position=initial;SetForegroundWindow(prev);}
                if(f.dir!=null&&Directory.Exists(f.dir)&&Path.GetFileName(f.dir).StartsWith("fixture-")){
                    foreach(string name in new[]{"LivePixel.exe","LivePixel.actions.txt","LivePixel.shortcuts.txt","LivePixel.fill-sample.dat","LivePixel.settings.json"}){
                        try { File.Delete(Path.Combine(f.dir,name)); }catch(IOException){}
                    }
                }
            }
        }
    }
}
