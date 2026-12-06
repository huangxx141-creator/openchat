package im.openchat.qa;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.os.Bundle;
import android.os.Handler;
import android.text.InputType;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewParent;
import android.view.WindowManager;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.widget.EditText;
import android.widget.ScrollView;
import android.widget.TextView;
import java.io.FileOutputStream;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.util.concurrent.ExecutorService;
import org.json.JSONArray;
import org.json.JSONObject;

/** Install separately and invoke only on a disposable emulator. Never export the client app's window. */
public final class RendererProbe extends Instrumentation {
    Activity activity;
    EditText editor;
    Method render;
    boolean fixture;
    int detached, anchorY;
    String anchor;
    @Override public void onCreate(Bundle args){super.onCreate(args);start();}
    interface Check {void run() throws Exception;}
    void main(Check task) throws Exception {
        Throwable[] failure={null};
        runOnMainSync(()->{try{task.run();}catch(Throwable t){failure[0]=t;}});
        if(failure[0]!=null)throw new Exception(failure[0]);
        waitForIdleSync();
    }
    static void check(boolean value,String message){if(!value)throw new AssertionError(message);}
    Object field(String name)throws Exception{
        Field f=activity.getClass().getDeclaredField(name);f.setAccessible(true);return f.get(activity);
    }
    JSONObject item(String type,String text)throws Exception{return new JSONObject().put("type",type).put("text",text);}
    JSONObject page(int first,int last)throws Exception{
        JSONArray list=new JSONArray();
        // Match the real chat shape: title, optional group action, then history.
        list.put(item("text","小组讨论 · 群聊"));
        list.put(item("button","查看群详情").put("action","open")
            .put("params",new JSONObject().put("route","group").put("id","fixture")));
        list.put(item("button","更早消息").put("action","chat.more_messages")
            .put("params",new JSONObject().put("before_seq",first).put("visible_latest",last)));
        for(int i=first;i<=last;i++){
            boolean mine=i%3==0;String[] samples={"我把讨论要点整理好了。","下次碰面一起把这个想法试一试。","收到，下午见。"};
            String text=samples[Math.floorMod(i,3)]+"  "+i;
            list.put(item("message",text).put("mine",mine).put("avatar_text",mine?"我":"林").put("sender",mine?"我":"小林")
                .put("detail",mine?"设备已收到":"小林").put("timestamp_ms",1726556000000L+i*60000L)
                .put("action","chat.delivery").put("message_id","msg_"+i).put("params",new JSONObject().put("message_id","msg_"+i)));
        }
        list.put(item("input","").put("key","draft").put("label","消息").put("multiline",true));
        list.put(item("button","保存草稿").put("action","chat.save_draft").put("params",new JSONObject().put("conversation_id","fixture")));
        list.put(item("button","发送").put("action","chat.send").put("params",new JSONObject().put("conversation_id","fixture")));
        return new JSONObject().put("id","fixture").put("title","小组讨论").put("route","chat").put("items",list);
    }
    View root(){return activity.findViewById(android.R.id.content);}
    static <T extends View>T first(View v,Class<T> c){
        if(c.isInstance(v))return c.cast(v);
        if(v instanceof ViewGroup)for(int i=0;i<((ViewGroup)v).getChildCount();i++){
            T x=first(((ViewGroup)v).getChildAt(i),c);if(x!=null)return x;
        }return null;
    }
    View lastMessage(View v){
        View result=null;
        if(v.getTag()!=null&&v.getTag().toString().startsWith("message:"))result=v;
        if(v instanceof ViewGroup)for(int i=0;i<((ViewGroup)v).getChildCount();i++){
            View x=lastMessage(((ViewGroup)v).getChildAt(i));if(x!=null)result=x;
        }
        return result;
    }
    TextView findAnchor(View v,String exact,int top,int bottom){
        if(v instanceof TextView){TextView t=(TextView)v;String s=t.getText().toString();int y=y(t);
            if(exact!=null?s.equals(exact):(s.contains("  ")&&y>=top&&y+t.getHeight()<bottom))return t;}
        if(v instanceof ViewGroup)for(int i=0;i<((ViewGroup)v).getChildCount();i++){
            TextView t=findAnchor(((ViewGroup)v).getChildAt(i),exact,top,bottom);if(t!=null)return t;}
        return null;
    }
    int y(View v){int[] pos=new int[2];v.getLocationOnScreen(pos);return pos[1];}
    @Override public void onStart(){
        Bundle result=new Bundle();
        try{
            String target=getTargetContext().getPackageName();fixture=target.equals("im.openchat.renderfixture");
            check(fixture||target.equals("im.weiyi.android.preview"),"unexpected package");
            activity=startActivitySync(new Intent().setClassName(target,"im.weiyi.android.MainActivity").addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            ((ExecutorService)field("worker")).submit(()->{}).get();
            waitForIdleSync();
            render=activity.getClass().getDeclaredMethod("render",JSONObject.class,boolean.class);render.setAccessible(true);
            main(()->{
                ((Handler)field("main")).removeCallbacksAndMessages(null);
                check((activity.getWindow().getAttributes().flags & WindowManager.LayoutParams.FLAG_SECURE)!=0,"screen shield disabled");
                render.invoke(activity,page(1,24),false);
            });
            main(()->{
                editor=first(root(),EditText.class);check(editor!=null,"missing message editor");
                ScrollView s=first(root(),ScrollView.class);
                View latest=lastMessage(s);
                check(latest!=null,"missing latest message row");
                check(latest.getTop() < s.getScrollY()+s.getHeight()
                    && latest.getBottom() <= s.getScrollY()+s.getHeight(),
                    "initial chat did not scroll to latest message");
                check((editor.getInputType()&InputType.TYPE_TEXT_FLAG_MULTI_LINE)!=0,"single-line composer");
                for(ViewParent p=editor.getParent();p!=null;p=p.getParent())check(!(p instanceof ScrollView),"composer scrolls out of view");
                editor.requestFocus();editor.setText("前缀 后缀");editor.setSelection(3);
                InputConnection ic=editor.onCreateInputConnection(new EditorInfo());
                check(ic!=null&&ic.setComposingText("pin",1),"cannot start IME composition");
                int start=BaseInputConnection.getComposingSpanStart(editor.getText()), selection=editor.getSelectionStart();
                check(start>=0,"fixture did not create composing span");
                editor.addOnAttachStateChangeListener(new View.OnAttachStateChangeListener(){
                    public void onViewAttachedToWindow(View v){}public void onViewDetachedFromWindow(View v){detached++;}});
                render.invoke(activity,page(1,25),true);
                check(editor==first(root(),EditText.class)&&editor.isAttachedToWindow()&&detached==0,"incoming message detached the editor");
                check(start==BaseInputConnection.getComposingSpanStart(editor.getText())&&selection==editor.getSelectionStart(),"refresh reset IME composition/cursor");
                ic.commitText("拼音",1);ic.commitText("\n第二行",1);
                check(editor.getText().toString().contains("拼音\n第二行"),"IME commit or newline lost");
            });
            main(()->{
                // At the top, the title and group controls precede the history.
                // The prepend anchor must still be the first visible message.
                ScrollView s=first(root(),ScrollView.class);s.scrollTo(0,0);
                TextView t=findAnchor(s,null,y(s)+4,y(s)+s.getHeight());
                check(t!=null,"top shape hid the first message");
                anchor=t.getText().toString();anchorY=y(t);
                render.invoke(activity,page(-20,24),true);
            });
            android.os.SystemClock.sleep(180);waitForIdleSync();
            main(()->{
                TextView t=findAnchor(root(),anchor,0,0);
                check(t!=null&&Math.abs(y(t)-anchorY)<=3,"top history prepend moved visible message");
                render.invoke(activity,page(1,24),false);
            });
            main(()->{ScrollView s=first(root(),ScrollView.class);s.scrollTo(0,s.getHeight()/2);});
            main(()->{
                ScrollView s=first(root(),ScrollView.class);
                TextView t=findAnchor(s,null,y(s)+4,y(s)+s.getHeight());check(t!=null,"no visible history anchor");
                anchor=t.getText().toString();anchorY=y(t);render.invoke(activity,page(-20,25),true);
            });
            android.os.SystemClock.sleep(180);waitForIdleSync();
            main(()->{
                TextView t=findAnchor(root(),anchor,0,0);check(t!=null&&Math.abs(y(t)-anchorY)<=3,"history prepend moved visible message");
                if(fixture) {
                    JSONObject sample=page(0,4);JSONArray rows=sample.getJSONArray("items");
                    String[] lines={"今天想先试哪一个功能？","先试群聊。小周晚上才上线，刚好看看他能不能补收。","好，我晚点跟他一起试。","我把碰面时间改到七点半了。","收到，晚上见。"};
                    for(int i=0;i<lines.length;i++)rows.getJSONObject(i+3).put("text",lines[i]);
                    render.invoke(activity,sample,false);
                    first(root(),ScrollView.class).scrollTo(0,0);
                }
            });
            main(()->{
                if(fixture) {
                    // This isolated fixture cannot load a client DB, contact a relay or capture another app.
                    View v=root();Bitmap b=Bitmap.createBitmap(v.getWidth(),v.getHeight(),Bitmap.Config.ARGB_8888);
                    v.draw(new Canvas(b));try(FileOutputStream f=activity.openFileOutput("renderer.png",0)){b.compress(Bitmap.CompressFormat.PNG,100,f);}b.recycle();
                }
            });
            if(!fixture){
                android.app.usage.StorageStatsManager manager=getTargetContext().getSystemService(android.app.usage.StorageStatsManager.class);
                android.app.usage.StorageStats stats=manager.queryStatsForPackage(
                    android.os.storage.StorageManager.UUID_DEFAULT,target,android.os.Process.myUserHandle());
                result.putLong("app_bytes",stats.getAppBytes());
                result.putLong("data_bytes",stats.getDataBytes());
                result.putLong("cache_bytes",stats.getCacheBytes());
            }
            result.putString("checks","PASS: latest-message entry scroll, top-shape history anchor, attached IME, Chinese composition/selection/newline, fixed composer, FLAG_SECURE");
            main(()->activity.finish());finish(Activity.RESULT_OK,result);
        }catch(Throwable t){result.putString("failure",t.toString());finish(Activity.RESULT_CANCELED,result);}
    }
}
