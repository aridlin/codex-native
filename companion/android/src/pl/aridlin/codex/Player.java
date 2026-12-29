package pl.aridlin.codex;

import android.graphics.*;
import android.media.*;
import android.view.*;
import android.widget.*;
import java.util.Locale;
import static pl.aridlin.codex.Press.*;

/** Play only the transferred bytes. No external URL, network source or autoplay. */
final class Player {
    private final MediaPlayer media=new MediaPlayer();
    private final TextView play,clock;
    private final SeekBar bar;
    private Surface surface;
    private boolean ready,closed,seeking;
    private final Runnable tick=new Runnable(){
        public void run(){
            if(!ready || closed)return;
            int pos=media.getCurrentPosition();
            if(!seeking)bar.setProgress(pos);
            clock.setText(stamp(pos)+" / "+stamp(media.getDuration()));
            if(media.isPlaying())bar.postDelayed(this,250);
        }
    };
    private static String stamp(int ms){
        int s=Math.max(0,ms/1000);
        return String.format(Locale.ROOT,"%d:%02d",s/60,s%60);
    }
    Player(Press ui,LinearLayout root,boolean video,byte[] bytes){
        FrameLayout stage=new FrameLayout(ui.ctx);
        stage.setBackgroundColor(Color.BLACK);
        root.addView(stage,new LinearLayout.LayoutParams(-1,0,1));
        if(video){
            TextureView view=new TextureView(ui.ctx);
            stage.addView(view,-1,-1);
            Runnable resize=()->{
                if(!ready || closed)return;
                int w=media.getVideoWidth(),h=media.getVideoHeight();
                if(w<1 || h<1 || stage.getWidth()==0 || stage.getHeight()==0)return;
                float scale=Math.min(stage.getWidth()/(float)w,stage.getHeight()/(float)h);
                view.setLayoutParams(new FrameLayout.LayoutParams(Math.round(w*scale),Math.round(h*scale),Gravity.CENTER));
            };
            stage.addOnLayoutChangeListener((v,a,b,c,d,e,f,g,h)->resize.run());
            media.setOnVideoSizeChangedListener((m,w,h)->resize.run());
            view.setSurfaceTextureListener(new TextureView.SurfaceTextureListener(){
                public void onSurfaceTextureAvailable(SurfaceTexture t,int w,int h){
                    if(closed)return;
                    surface=new Surface(t);media.setSurface(surface);resize.run();
                    if(ready)media.seekTo(media.getCurrentPosition());
                }
                public void onSurfaceTextureSizeChanged(SurfaceTexture t,int w,int h){}
                public void onSurfaceTextureUpdated(SurfaceTexture t){}
                public boolean onSurfaceTextureDestroyed(SurfaceTexture t){
                    if(!closed){pause();media.setSurface(null);}
                    if(surface!=null){surface.release();surface=null;}
                    return true;
                }
            });
        }else{
            TextView sheet=ui.label("///   AUDIO",28,PAPER);
            sheet.setBackground(ui.new Plate(true,true));sheet.setGravity(Gravity.CENTER);
            stage.addView(sheet,new FrameLayout.LayoutParams(-1,ui.d(120),Gravity.CENTER));
        }
        clock=ui.label("Loading…",14,INK);
        ui.pad(clock,8,8);ui.add(root,clock);
        bar=new SeekBar(ui.ctx);bar.setEnabled(false);ui.add(root,bar);
        bar.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener(){
            public void onProgressChanged(SeekBar s,int pos,boolean user){
                if(user && ready)clock.setText(stamp(pos)+" / "+stamp(media.getDuration()));
            }
            public void onStartTrackingTouch(SeekBar s){seeking=true;}
            public void onStopTrackingTouch(SeekBar s){
                seeking=false;
                if(ready)media.seekTo(s.getProgress(),MediaPlayer.SEEK_CLOSEST);
            }
        });
        play=ui.key("PLAY",true,this::toggle);play.setEnabled(false);ui.add(root,play);
        media.setOnPreparedListener(m->{
            if(closed)return;
            ready=true;play.setEnabled(true);bar.setEnabled(true);bar.setMax(m.getDuration());
            stage.requestLayout();m.seekTo(0);tick.run();
        });
        media.setOnCompletionListener(m->{if(!closed){play.setText("REPLAY");tick.run();}});
        media.setOnErrorListener((m,what,extra)->{failed();return true;});
        try{
            media.setDataSource(new MediaDataSource(){
                public int readAt(long pos,byte[] buffer,int offset,int size){
                    if(size==0)return 0;
                    if(pos<0 || pos>=bytes.length)return -1;
                    int count=Math.min(size,bytes.length-(int)pos);
                    System.arraycopy(bytes,(int)pos,buffer,offset,count);return count;
                }
                public long getSize(){return bytes.length;}
                public void close(){}
            });
            media.prepareAsync();
        }catch(Exception e){failed();}
    }
    private void failed(){
        ready=false;bar.setEnabled(false);play.setEnabled(false);
        clock.setText("Playback unavailable. Save a copy to open it elsewhere.");
    }
    private void toggle(){
        if(!ready || closed)return;
        if(media.isPlaying())pause();
        else{media.start();play.setText("PAUSE");bar.removeCallbacks(tick);tick.run();}
    }
    void pause(){
        if(!closed && ready && media.isPlaying()){media.pause();play.setText("PLAY");}
    }
    void close(){
        if(closed)return;
        closed=true;ready=false;
        bar.removeCallbacks(tick);media.release();
        if(surface!=null){surface.release();surface=null;}
    }
}
