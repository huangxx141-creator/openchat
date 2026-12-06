"""Build a local renderer test runner. The standalone fixture has no native library or Internet permission."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile
from xml.etree import ElementTree as ET
from zipfile import ZipFile, ZIP_DEFLATED

here = Path(__file__).resolve().parent

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--fixture", action="store_true")
    p.add_argument("--debug-keystore", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    args = p.parse_args()
    target = "im.openchat.renderfixture" if args.fixture else "im.weiyi.android.preview"
    pkg = target if args.fixture else "im.openchat.renderprobe"
    sdk = Path(os.environ["ANDROID_HOME"])
    bt = sdk/"build-tools"/"36.0.0"
    platform = sdk/"platforms"/"android-36"/"android.jar"
    jdk = Path(os.environ["JAVA_HOME"])/"bin"
    exe,bat = (".exe",".bat") if os.name == "nt" else ("","")
    def run(*argv): subprocess.run(list(map(str,argv)),check=True)
    with tempfile.TemporaryDirectory() as temp:
        d = Path(temp); (d/"classes").mkdir(); (d/"dex").mkdir()
        ns = "http://schemas.android.com/apk/res/android"
        ET.register_namespace("android", ns)
        def attrs(**kw): return {"{"+ns+"}"+k:v for k,v in kw.items()}
        m=ET.Element("manifest",{"package":pkg,**attrs(versionCode="1",versionName="1")})
        ET.SubElement(m,"uses-sdk",attrs(minSdkVersion="26",targetSdkVersion="34"))
        app=ET.SubElement(m,"application",attrs(label="OpenChat renderer test",debuggable="true",
            allowBackup="false",theme="@android:style/Theme.Material.Light.NoActionBar"))
        if args.fixture:
            ET.SubElement(app,"activity",attrs(name="im.weiyi.android.MainActivity",exported="false",
                windowSoftInputMode="adjustResize"))
        ET.SubElement(m,"instrumentation",attrs(name="im.openchat.qa.RendererProbe",targetPackage=target))
        ET.ElementTree(m).write(d/"AndroidManifest.xml",encoding="utf-8",xml_declaration=True)
        run(bt/("aapt2"+exe),"link","-I",platform,"--manifest",d/"AndroidManifest.xml","-o",d/"base.apk")
        java=[here/"RendererProbe.java"]
        if args.fixture: java.extend(sorted((here.parent/"src/main/java").rglob("*.java")))
        run(jdk/("javac"+exe),"--release","8","-encoding","UTF-8","-classpath",platform,"-d",d/"classes",*java)
        run(jdk/("jar"+exe),"cf",d/"classes.jar","-C",d/"classes",".")
        run(bt/("d8"+bat),"--release","--min-api","26","--lib",platform,"--output",d/"dex",d/"classes.jar")
        with ZipFile(d/"base.apk","a",compression=ZIP_DEFLATED) as apk: apk.write(d/"dex/classes.dex","classes.dex")
        run(bt/("zipalign"+exe),"-f","4",d/"base.apk",d/"aligned.apk")
        run(bt/("apksigner"+bat),"sign","--ks",args.debug_keystore,"--ks-key-alias","androiddebugkey",
            "--ks-pass","pass:android","--key-pass","pass:android","--out",args.out,d/"aligned.apk")

if __name__=="__main__": main()
