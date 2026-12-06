package im.weiyi.android;

import android.Manifest;
import android.app.Activity;
import android.app.AlertDialog;
import android.content.pm.PackageManager;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.ImageFormat;
import android.graphics.Paint;
import android.hardware.Camera;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.widget.Toast;
import java.util.function.Consumer;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/** Platform camera/Canvas only. Rust encodes and reads the invitation; no frame is persisted. */
@SuppressWarnings("deprecation")
final class QrHardware {
    static final int REQUEST=4236;
    private static native byte[] nativeModules(String text, boolean legacy);
    private static native String nativeRead(int w,int h,byte[] nv21);
    private static Scan active;
    private static Activity requesting;
    private static Consumer<String> pending;

    static View image(Activity a,String value) {
        View v=grid(a,value,false);
        v.setFocusable(true);v.setContentDescription("好友邀请二维码，点按放大或切换旧版格式");
        v.setOnClickListener(ignored->large(a,value,false));return v;
    }
    private static void large(Activity a,String value,boolean legacy){
        AlertDialog d=new AlertDialog.Builder(a).setTitle(legacy?"旧版兼容二维码":"好友邀请二维码")
            .setView(grid(a,value,legacy)).setPositiveButton("关闭",null)
            .setNeutralButton(legacy?"紧凑格式":"旧版格式",(dialog,w)->large(a,value,!legacy)).create();
        d.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);d.show();
    }
    private static View grid(Activity a,String value,boolean legacy) {
        final byte[] bits=nativeModules(value,legacy);
        if(bits==null){android.widget.TextView t=new android.widget.TextView(a);
            t.setText("这份邀请过长，无法显示此格式二维码，请手动复制邀请口令。");return t;}
        return new View(a) {
            final Paint paint=new Paint();
            { setContentDescription("好友邀请二维码"); }
            @Override protected void onMeasure(int w,int h){
                int side=resolveSize(getResources().getDisplayMetrics().widthPixels,w);
                setMeasuredDimension(side,resolveSize(side,h));
            }
            @Override protected void onDraw(Canvas c){
                c.drawColor(Color.WHITE);
                if(bits==null)return;
                int n=(int)Math.sqrt(bits.length), p=Math.min(getWidth(),getHeight())/(n+8);
                if(p<1)return;
                int ox=(getWidth()-n*p)/2, oy=(getHeight()-n*p)/2;
                paint.setColor(Color.BLACK);
                for(int y=0;y<n;y++)for(int x=0;x<n;x++)if(bits[y*n+x]!=0)
                    c.drawRect(ox+x*p,oy+y*p,ox+(x+1)*p,oy+(y+1)*p,paint);
            }
        };
    }
    static void scan(Activity a, Consumer<String> callback) {
        if(a.checkSelfPermission(Manifest.permission.CAMERA)!=PackageManager.PERMISSION_GRANTED){
            requesting=a; pending=callback;
            a.requestPermissions(new String[]{Manifest.permission.CAMERA},REQUEST); return;
        }
        if(active!=null)active.close();
        active=new Scan(a,callback); active.show();
    }
    static void permissionResult(Activity a,int[] results){
        if(requesting!=a)return;
        Consumer<String> cb=pending; pending=null; requesting=null;
        if(cb!=null && results.length>0 && results[0]==PackageManager.PERMISSION_GRANTED)scan(a,cb);
        else Toast.makeText(a,"没有相机权限，可粘贴邀请口令",Toast.LENGTH_SHORT).show();
    }
    static void pause(Activity a){ if(active!=null && active.a==a)active.close(); }
    static void destroy(Activity a){pause(a); if(requesting==a){requesting=null;pending=null;}}
    private static final class Scan implements SurfaceHolder.Callback {
        final Activity a; final Consumer<String> cb; final SurfaceView surface;
        final ExecutorService reader=Executors.newSingleThreadExecutor();
        final AlertDialog dialog;
        Camera camera; boolean closed; long last;
        Scan(Activity act,Consumer<String> result){
            a=act;cb=result;surface=new SurfaceView(a);
            dialog=new AlertDialog.Builder(a).setTitle("扫描好友邀请").setView(surface)
                .setNegativeButton("取消",null).create();
            dialog.setOnDismissListener(d->close());surface.getHolder().addCallback(this);
        }
        void show(){dialog.show(); dialog.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);}
        public void surfaceCreated(SurfaceHolder holder){
            try{
                Camera.CameraInfo info=new Camera.CameraInfo();
                int id=0;
                for(int i=0;i<Camera.getNumberOfCameras();i++){
                    Camera.getCameraInfo(i,info);
                    if(info.facing==Camera.CameraInfo.CAMERA_FACING_BACK){id=i;break;}
                }
                Camera.getCameraInfo(id,info);
                camera=Camera.open(id);
                Camera.Parameters p=camera.getParameters();
                Camera.Size best=null;
                for(Camera.Size s:p.getSupportedPreviewSizes()){
                    if(s.width<=1920 && s.height<=1080 && (best==null || s.width*s.height>best.width*best.height))best=s;
                }
                if(best==null)throw new IllegalStateException();
                p.setPreviewSize(best.width,best.height); p.setPreviewFormat(ImageFormat.NV21);
                if(p.getSupportedFocusModes()!=null && p.getSupportedFocusModes().contains(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE))
                    p.setFocusMode(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE);
                int display=a.getWindowManager().getDefaultDisplay().getRotation()*90;
                int degrees=info.facing==Camera.CameraInfo.CAMERA_FACING_FRONT
                    ? (360-(info.orientation+display)%360)%360 : (info.orientation-display+360)%360;
                camera.setParameters(p);camera.setDisplayOrientation(degrees);camera.setPreviewDisplay(holder);camera.startPreview(); next();
            }catch(Exception e){Toast.makeText(a,"无法打开相机，可粘贴邀请口令",Toast.LENGTH_SHORT).show();close();}
        }
        void next(){
            if(closed || camera==null)return;
            camera.setOneShotPreviewCallback((data,cam)->{
                if(closed || data==null)return;
                Camera.Size s=cam.getParameters().getPreviewSize();
                reader.execute(()->{
                    String result=nativeRead(s.width,s.height,data);
                    a.runOnUiThread(()->{if(closed)return;
                        if(result!=null){close(); cb.accept(result);}
                        else surface.postDelayed(this::next,180);
                    });
                });
            });
        }
        void close(){
            if(closed)return;closed=true;
            if(camera!=null){try{camera.setPreviewCallback(null);camera.stopPreview();}catch(RuntimeException ignored){}camera.release();camera=null;}
            reader.shutdown(); if(active==this)active=null;if(dialog.isShowing())dialog.dismiss();
        }
        public void surfaceDestroyed(SurfaceHolder h){close();}
        public void surfaceChanged(SurfaceHolder h,int format,int w,int height){}
    }
}
