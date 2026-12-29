package pl.aridlin.codex;

import android.app.Service;
import android.content.Intent;
import android.graphics.*;
import android.graphics.pdf.PdfRenderer;
import android.os.*;

/** Render a single bounded page in a separate process with no app permissions. */
public final class PdfWorker extends Service {
    private HandlerThread worker;
    @Override public IBinder onBind(Intent intent){
        worker=new HandlerThread("pdf-page");worker.start();
        return new Messenger(new Handler(worker.getLooper(),this::render)).getBinder();
    }
    @SuppressWarnings("deprecation")
    private boolean render(Message request){
        Message answer=Message.obtain();
        try(ParcelFileDescriptor file=request.getData().getParcelable("pdf");
            PdfRenderer pdf=new PdfRenderer(file);
            PdfRenderer.Page page=pdf.openPage(request.arg1)){
            int w=page.getWidth(),h=page.getHeight();
            if(w<=0 || h<=0)throw new IllegalArgumentException();
            float k=2048f/Math.max(w,h);
            Bitmap b=Bitmap.createBitmap(Math.max(1,Math.round(w*k)),Math.max(1,Math.round(h*k)),Bitmap.Config.ARGB_8888);
            b.eraseColor(Color.WHITE);
            page.render(b,null,null,PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY);
            answer.arg1=request.arg1;
            answer.arg2=pdf.getPageCount();
            answer.getData().putParcelable("page",b);
        }catch(Exception e){answer.arg2=0;}
        try{request.replyTo.send(answer);}catch(RemoteException ignored){}
        return true;
    }
    @Override public void onDestroy(){
        if(worker!=null)worker.quitSafely();
        super.onDestroy();
    }
}
