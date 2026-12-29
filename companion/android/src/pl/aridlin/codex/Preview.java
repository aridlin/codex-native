package pl.aridlin.codex;

import android.app.Dialog;
import android.content.*;
import android.graphics.*;
import android.os.*;
import android.view.*;
import android.widget.*;
import java.io.*;
import java.nio.*;
import java.nio.charset.*;
import java.util.Locale;
import java.util.concurrent.*;
import static pl.aridlin.codex.Press.*;

final class Preview implements ServiceConnection {
    private static final ExecutorService io=Executors.newSingleThreadExecutor();
    private final Main owner;
    private final Press ui;
    private final LinearLayout root;
    private final Dialog dialog;
    private final byte[] bytes;
    private final String name;
    private final Handler timer=new Handler(Looper.getMainLooper());
    private final Runnable timeout=this::error;
    private ImageView image;
    private ScrollView scroll;
    private HorizontalScrollView horizontal;
    private TextView status,prev,next,scale;
    private Messenger pdf;
    private int page,count;
    private boolean closed,bound,zoom,loading;
    private Player player;
    private static String ext(String name){
        return name.substring(name.lastIndexOf('.')+1).toLowerCase(Locale.ROOT);
    }
    static String kind(String name){
        switch(ext(name)){
            case "jpeg":case "png":case "gif":case "webp":case "jpg":case "bmp":return "IMAGE";
            case "mp4":case "mov":case "m4v":case "webm":case "mkv":case "3gp":return "VIDEO";
            case "mp3":case "wav":case "aac":case "ogg":case "flac":case "m4a":case "opus":return "AUDIO";
            case "pdf":return "PDF";
            case "md":case "markdown":case "txt":case "log":return "TEXT";
            case "c":case "h":case "cpp":case "hpp":case "java":case "kt":case "css":case "html":case "js":
            case "ts":case "toml":case "ini":case "json":case "xml":case "yaml":case "yml":case "csv":
            case "py":case "rb":case "sh":case "rs":case "go":case "sql":case "svg":return "CODE";
            default:return "FILE";
        }
    }
    static Bitmap bitmap(byte[] bytes,int edge){
        BitmapFactory.Options opts=new BitmapFactory.Options();
        opts.inJustDecodeBounds=true;
        BitmapFactory.decodeByteArray(bytes,0,bytes.length,opts);
        if(opts.outWidth<1 || opts.outHeight<1 || opts.outWidth>32768 || opts.outHeight>32768)return null;
        opts.inSampleSize=1;
        while(Math.max(opts.outWidth,opts.outHeight)/opts.inSampleSize>edge)opts.inSampleSize*=2;
        opts.inJustDecodeBounds=false;
        return BitmapFactory.decodeByteArray(bytes,0,bytes.length,opts);
    }
    Preview(Main owner,Press ui,String name,byte[] bytes){
        this.owner=owner;this.ui=ui;this.name=name;this.bytes=bytes;
        dialog=new Dialog(owner,android.R.style.Theme_Material_NoActionBar);
        root=ui.box(false);root.setBackgroundColor(PAPER);
        root.setOnApplyWindowInsetsListener((v,ins)->{
            if(Build.VERSION.SDK_INT>=30){
                Insets a=ins.getInsets(WindowInsets.Type.systemBars()|WindowInsets.Type.displayCutout());
                v.setPadding(a.left+ui.d(12),a.top+ui.d(12),a.right+ui.d(12),a.bottom+ui.d(12));
            }else ui.pad(v,12,12);
            return ins;
        });
        String type=kind(name);
        LinearLayout row=ui.box(true);
        ui.fill(row,ui.label("///  "+type,15,GREEN));
        row.addView(ui.key("SAVE",true,()->owner.saveFile(name,bytes)));
        TextView close=ui.key("CLOSE",false,dialog::dismiss);
        row.addView(close);
        ((LinearLayout.LayoutParams)close.getLayoutParams()).leftMargin=ui.d(6);
        ui.add(root,row);
        TextView title=ui.label(name,16,INK);title.setMaxLines(2);
        title.setEllipsize(android.text.TextUtils.TruncateAt.MIDDLE);ui.add(root,title);
        status=ui.label("Loading…",13,MUTE);ui.add(root,status);
        dialog.setContentView(root);
        dialog.setOnDismissListener(d->release());
        dialog.show();
        switch(type){
            case "AUDIO":case "VIDEO":
                status.setVisibility(View.GONE);
                player=new Player(ui,root,type.equals("VIDEO"),bytes);
                break;
            case "PDF":
                sheet(true);
                try{bound=owner.bindService(new Intent(owner,PdfWorker.class),this,Context.BIND_AUTO_CREATE);}
                catch(RuntimeException ignored){}
                if(!bound)error();else timer.postDelayed(timeout,15000);
                break;
            case "IMAGE":
                sheet(false);
                io.execute(()->{
                    Bitmap b=bitmap(bytes,2048);
                    timer.post(()->{if(!closed){if(b==null)error();else showImage(b);}});
                });
                break;
            case "CODE":case "TEXT":text(type);break;
            default:error();
        }
    }
    private void text(String type){
        String source;
        try{
            int n=Math.min(128*1024,bytes.length);
            CharsetDecoder decoder=StandardCharsets.UTF_8.newDecoder();
            CharBuffer out=CharBuffer.allocate(n+1);
            CoderResult result=decoder.decode(ByteBuffer.wrap(bytes,0,n),out,bytes.length==n);
            if(result.isError()){error();return;}
            source=out.flip().toString();
            if(source.indexOf(0)>=0){error();return;}
        }catch(Exception e){error();return;}
        status.setText(bytes.length>128*1024?"First 128 KiB · Save for the full file":"UTF-8   /   "+bytes.length+" bytes");
        ScrollView s=new ScrollView(owner);LinearLayout content=ui.box(false);s.addView(content);
        root.addView(s,new LinearLayout.LayoutParams(-1,0,1));
        if(type.equals("CODE"))Rich.code(ui,content,ext(name),source);
        else if(ext(name).startsWith("md") || ext(name).equals("markdown"))Rich.reply(ui,content,source);
        else{
            TextView t=ui.label(source,15,INK);t.setTypeface(Typeface.MONOSPACE);
            t.setTextIsSelectable(true);ui.add(content,t);
        }
    }
    private void sheet(boolean pages){
        scroll=new ScrollView(owner);horizontal=new HorizontalScrollView(owner);
        image=new ImageView(owner);image.setScaleType(ImageView.ScaleType.FIT_CENTER);
        // HorizontalScrollView measures its direct child without a width constraint.
        // Size the ImageView inside a frame so FIT_CENTER gets the viewport width.
        FrameLayout sheet=new FrameLayout(owner);
        sheet.addView(image,1,1);
        horizontal.addView(sheet);scroll.addView(horizontal);
        root.addView(scroll,new LinearLayout.LayoutParams(-1,0,1));
        LinearLayout row=ui.box(true);
        prev=ui.key("‹ PREV",false,()->render(page-1));
        next=ui.key("NEXT ›",false,()->render(page+1));
        scale=ui.key("2×",true,()->{zoom=!zoom;layout();});
        if(pages)ui.fill(row,prev);
        ui.fill(row,scale);
        if(pages)ui.fill(row,next);
        root.addView(row);controls(false);
        scroll.addOnLayoutChangeListener((v,a,b,c,d,e,f,g,h)->{
            if((c-a!=g-e || d-b!=h-f) && image.getDrawable()!=null)layout();
        });
    }
    private void controls(boolean enabled){
        prev.setEnabled(enabled && page>0);next.setEnabled(enabled && page+1<count);
        scale.setEnabled(enabled);
        for(TextView t:new TextView[]{prev,next,scale})t.setAlpha(t.isEnabled()?1f:.4f);
    }
    private void layout(){
        int w=scroll.getWidth(),h=scroll.getHeight();
        if(w==0 || h==0 || image.getDrawable()==null)return;
        int iw=image.getDrawable().getIntrinsicWidth(),ih=image.getDrawable().getIntrinsicHeight();
        float k=Math.min(w/(float)iw,h/(float)ih)*(zoom?2:1);
        image.setLayoutParams(new FrameLayout.LayoutParams(Math.max(w,Math.round(k*iw)),Math.max(h,Math.round(k*ih))));
        horizontal.scrollTo(0,0);scroll.scrollTo(0,0);scale.setText(zoom?"FIT":"2×");
    }
    private void showImage(Bitmap b){
        image.setImageBitmap(b);layout();controls(true);
        status.setText(count>0?"PAGE   "+(page+1)+" / "+count:"IMAGE   /   "+b.getWidth()+" × "+b.getHeight());
    }
    private void error(){
        if(closed)return;
        loading=false;
        status.setTextColor(ALERT);status.setText("Preview unavailable. Save a copy to open it elsewhere.");
    }
    @Override public void onServiceConnected(ComponentName n,IBinder binder){
        if(closed)return;
        pdf=new Messenger(binder);render(0);
    }
    @Override public void onServiceDisconnected(ComponentName n){pdf=null;error();}
    @SuppressWarnings("deprecation")
    private void render(int index){
        if(closed || pdf==null || loading || index<0 || (count>0 && index>=count))return;
        loading=true;controls(false);status.setText("Loading page…");
        timer.removeCallbacks(timeout);timer.postDelayed(timeout,15000);
        Messenger dest=pdf;
        Messenger reply=new Messenger(new Handler(Looper.getMainLooper(),m->{
            if(!closed && loading && dest==pdf){
                timer.removeCallbacks(timeout);loading=false;
                Bitmap result=m.getData().getParcelable("page");
                if(result==null || m.arg2==0)error();
                else{count=m.arg2;page=m.arg1;showImage(result);}
            }
            return true;
        }));
        io.execute(()->{
            try{
                // Unlink before writing. Only the read descriptor goes to the isolated process.
                File f=File.createTempFile("page-",".tmp",owner.getCacheDir());
                try(FileOutputStream writer=new FileOutputStream(f);
                    ParcelFileDescriptor fd=ParcelFileDescriptor.open(f,ParcelFileDescriptor.MODE_READ_ONLY)){
                    if(!f.delete())throw new IOException();
                    writer.write(bytes);writer.flush();
                    Message req=Message.obtain();req.arg1=index;req.replyTo=reply;
                    req.getData().putParcelable("pdf",fd);dest.send(req);
                }finally{if(f.exists())f.delete();}
            }catch(Exception e){timer.post(this::error);}
        });
    }
    void pause(){if(player!=null)player.pause();}
    void dismiss(){dialog.dismiss();release();}
    private void release(){
        if(closed)return;
        closed=true;timer.removeCallbacks(timeout);
        if(bound)owner.unbindService(this);
        if(player!=null)player.close();
        owner.closedPreview(this);
    }
}
