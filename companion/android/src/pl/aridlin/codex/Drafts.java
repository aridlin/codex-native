package pl.aridlin.codex;

import android.content.Context;
import android.os.Handler;
import android.os.Looper;
import android.util.AtomicFile;
import android.util.Base64;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.*;
import java.util.concurrent.*;
import java.util.function.Consumer;
import javax.crypto.Cipher;
import javax.crypto.spec.GCMParameterSpec;
import org.json.*;

/** One local store per pairing. The UI owns the metadata, a single worker owns
 * disk operations. Only the current attachment needs to be loaded into RAM.
 * Save the attachment before publishing its reference, and reap old copies
 * only after the new index has been committed.
 */
final class Drafts {
    private static final ExecutorService io=Executors.newSingleThreadExecutor();
    private static final Handler ui=new Handler(Looper.getMainLooper());
    private static final String INDEX="drafts.v1";
    private final File dir;
    private final String scope;
    private final Runnable changed;
    private final ArrayList<JSONObject> entries=new ArrayList<>();
    private boolean closed;
    boolean ready,failed;

    Drafts(Context ctx,Pair pair,Runnable changed){
        this.changed=changed;
        dir=new File(ctx.getNoBackupFilesDir(),"phone-drafts");
        scope="codex-native.phone-drafts.v1/"+pair.channel+"/";
        io.execute(()->{
            try{
                if(!dir.isDirectory() && !dir.mkdirs())throw new IOException();
                AtomicFile index=file(INDEX);
                JSONArray saved=new JSONArray();
                if(index.getBaseFile().exists() || new File(dir,INDEX+".bak").exists())
                    saved=new JSONArray(new String(read(INDEX),StandardCharsets.UTF_8));
                ArrayList<JSONObject> all=new ArrayList<>();
                for(int i=0;i<saved.length();i++)all.add(saved.getJSONObject(i));
                ui.post(()->{if(!closed){entries.addAll(all);ready=true;changed.run();}});
            }catch(Exception e){report(false);}
        });
    }
    private AtomicFile file(String name) throws IOException {
        if(!name.equals(INDEX) && !name.matches("file-[a-f0-9-]{36}"))throw new IOException();
        return new AtomicFile(new File(dir,name));
    }
    private byte[] read(String name) throws Exception {
        byte[] bytes=file(name).readFully();
        if(bytes.length<28)throw new IOException();
        Cipher c=Cipher.getInstance("AES/GCM/NoPadding");
        c.init(Cipher.DECRYPT_MODE,Pair.storageKey(),new GCMParameterSpec(128,bytes,0,12));
        c.updateAAD((scope+name).getBytes(StandardCharsets.UTF_8));
        return c.doFinal(bytes,12,bytes.length-12);
    }
    private void write(String name,byte[] bytes) throws Exception {
        Cipher c=Cipher.getInstance("AES/GCM/NoPadding");
        c.init(Cipher.ENCRYPT_MODE,Pair.storageKey());
        c.updateAAD((scope+name).getBytes(StandardCharsets.UTF_8));
        byte[] iv=c.getIV();
        if(iv.length!=12)throw new IOException();
        byte[] encrypted=c.doFinal(bytes);
        AtomicFile out=file(name);
        FileOutputStream stream=out.startWrite();
        try{
            stream.write(iv);stream.write(encrypted);
            out.finishWrite(stream);
        }catch(Exception e){out.failWrite(stream);throw e;}
    }
    private void report(boolean ok){
        ui.post(()->{
            if(closed)return;
            boolean update=failed!=(!ok);
            failed=!ok;
            if(update)changed.run();
        });
    }
    List<JSONObject> all(){return Collections.unmodifiableList(entries);}
    JSONObject find(String thread){
        if(!thread.isEmpty())
            for(JSONObject d:entries)if(d.optString("thread").equals(thread))return d;
        return null;
    }
    void remove(String slot){
        if(entries.removeIf(d->slot.equals(d.optString("slot"))))persist("","");
    }
    void put(JSONObject entry,String payload){
        if(!ready || closed)return;
        String slot=entry.optString("slot");
        entries.removeIf(d->slot.equals(d.optString("slot")));
        entries.add(0,entry);
        persist(entry.optString("blob"),payload);
    }
    private void persist(String blob,String payload){
        ArrayList<JSONObject> snapshot=new ArrayList<>(entries);
        io.execute(()->{
            try{
                if(!blob.isEmpty() && !payload.isEmpty() && !file(blob).getBaseFile().exists())
                    write(blob,Base64.decode(payload,Base64.NO_WRAP));
                Set<String> used=new HashSet<>();
                JSONArray data=new JSONArray();
                for(JSONObject d:snapshot){data.put(d);used.add(d.optString("blob"));}
                write(INDEX,data.toString().getBytes(StandardCharsets.UTF_8));
                File[] files=dir.listFiles();
                if(files!=null)for(File f:files)
                    if(f.getName().startsWith("file-") && !used.contains(f.getName()))f.delete();
                report(true);
            }catch(Exception e){report(false);}
        });
    }
    void loadFile(String blob,Consumer<String> done){
        io.execute(()->{
            String encoded="";
            try{encoded=Base64.encodeToString(read(blob),Base64.NO_WRAP);}catch(Exception e){/* Keep the reference. */}
            String result=encoded;
            ui.post(()->{if(!closed)done.accept(result);});
        });
    }
    void forget(){
        closed=true;
        entries.clear();
        io.execute(()->{
            File[] files=dir.listFiles();
            if(files!=null)for(File f:files)f.delete();
            dir.delete();
        });
    }
}
