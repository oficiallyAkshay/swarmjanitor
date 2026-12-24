# usage: run.sh cmd... ; prints peak RSS (VmHWM) and CPU ms, by polling /proc until exit
"$@" > /dev/null & p=$!
hw=0; while kill -0 $p 2>/dev/null; do v=$(awk '/VmHWM/{print $2}' /proc/$p/status 2>/dev/null); [ -n "$v" ] && hw=$v; s=$(awk '{print $14+$15}' /proc/$p/stat 2>/dev/null); [ -n "$s" ] && cpu=$s; sleep 0.01; done
echo "peakKB=$hw cpuTicks=$cpu(100/s)"
