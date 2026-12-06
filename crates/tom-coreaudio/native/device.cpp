// HAL probe and stream-format validation adapted from the accepted DRT candidate.
#include <CoreAudio/CoreAudio.h>
#include <CoreFoundation/CoreFoundation.h>
#include <mach/mach_time.h>
#include <sys/sysctl.h>

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <fstream>
#include <iomanip>
#include <iostream>
#include <memory>
#include <optional>
#include <string>
#include <sstream>
#include <vector>

namespace {
const auto global = kAudioObjectPropertyScopeGlobal;
const auto output = kAudioDevicePropertyScopeOutput;
constexpr UInt32 system = kAudioObjectSystemObject;


template<typename T>
std::optional<T> read(AudioObjectID object, AudioObjectPropertySelector selector,
                      AudioObjectPropertyScope scope = global, UInt32 element = 0) {
    AudioObjectPropertyAddress address{selector,scope,element};
    T value{};
    UInt32 size=sizeof(value);
    if (AudioObjectGetPropertyData(object,&address,0,nullptr,&size,&value) || size!=sizeof(value))
        return std::nullopt;
    return value;
}

template<typename T>
std::vector<T> list(AudioObjectID object, AudioObjectPropertySelector selector,
                    AudioObjectPropertyScope scope = global) {
    AudioObjectPropertyAddress address{selector,scope,0};
    UInt32 size=0;
    if (AudioObjectGetPropertyDataSize(object,&address,0,nullptr,&size) || size%sizeof(T) || size>65536)
        return {};
    std::vector<T> values(size/sizeof(T));
    if (!size || AudioObjectGetPropertyData(object,&address,0,nullptr,&size,values.data())) return {};
    values.resize(size/sizeof(T));
    return values;
}

std::string label(AudioObjectID object, AudioObjectPropertySelector selector) {
    auto value=read<CFStringRef>(object,selector);
    if (!value || !*value) return {};
    char buffer[512]{};
    CFStringGetCString(*value,buffer,sizeof buffer,kCFStringEncodingUTF8);
    CFRelease(*value);
    return buffer;
}

void quote(std::ostream& out, const std::string& value) {
    out << '"';
    for (unsigned char ch : value) {
        if (ch=='"' || ch=='\\') out << '\\';
        if (ch<32) out << ' ';
        else out << static_cast<char>(ch);
    }
    out << '"';
}

template<typename T>
void property(std::ostream& out, const char* name, std::optional<T> value) {
    out << ",\"" << name << "\":";
    if (value) out << *value; else out << "null";
}

struct Device {
    AudioObjectID id{};
    std::string name, uid;
    AudioStreamID stream{};
    AudioStreamBasicDescription format{}, physical{};
    UInt32 period{}, channels{};
    Float64 rate{};
    std::optional<Float32> master, left, right;
    std::optional<UInt32> muted;
    bool compatible{};
};

std::optional<Device> find(const char* expected_uid) {
    for (auto id : list<AudioObjectID>(system,kAudioHardwarePropertyDevices)) {
        if (read<UInt32>(id,kAudioDevicePropertyTransportType)!=kAudioDeviceTransportTypeBuiltIn) continue;
        auto streams=list<AudioStreamID>(id,kAudioDevicePropertyStreams,output);
        if (streams.size()!=1) continue;
        auto uid=label(id,kAudioDevicePropertyDeviceUID);
        if (*expected_uid && uid!=expected_uid) continue;
        Device d;
        d.id=id;
        d.uid=uid;
        d.name=label(id,kAudioObjectPropertyName);
        d.stream=streams.front();
        d.format=read<AudioStreamBasicDescription>(d.stream,kAudioStreamPropertyVirtualFormat).value_or(AudioStreamBasicDescription{});
        d.physical=read<AudioStreamBasicDescription>(d.stream,kAudioStreamPropertyPhysicalFormat).value_or(AudioStreamBasicDescription{});
        d.rate=read<Float64>(id,kAudioDevicePropertyNominalSampleRate).value_or(0);
        d.period=read<UInt32>(id,kAudioDevicePropertyBufferFrameSize).value_or(0);
        d.channels=d.format.mChannelsPerFrame;
        d.master=read<Float32>(id,kAudioDevicePropertyVolumeScalar,output);
        d.left=read<Float32>(id,kAudioDevicePropertyVolumeScalar,output,1);
        d.right=read<Float32>(id,kAudioDevicePropertyVolumeScalar,output,2);
        d.muted=read<UInt32>(id,kAudioDevicePropertyMute,output);
        d.compatible=read<UInt32>(id,kAudioDevicePropertyDeviceIsAlive)==1 &&
            list<AudioStreamID>(id,kAudioDevicePropertyStreams,kAudioDevicePropertyScopeInput).empty() &&
            d.uid=="BuiltInSpeakerDevice" && d.channels==2 && d.format.mFormatID==kAudioFormatLinearPCM &&
            (d.format.mFormatFlags & kAudioFormatFlagIsFloat) &&
            !(d.format.mFormatFlags & kAudioFormatFlagIsBigEndian) && d.format.mBitsPerChannel==32 &&
            d.rate>=8000 && d.rate<=96000 && d.rate==d.format.mSampleRate &&
            d.period>=32 && d.period<=2048 && (d.master || (d.left && d.right)) &&
            !d.muted.value_or(0) && d.master.value_or(d.left.value_or(0))>0;
        return d;
    }
    return std::nullopt;
}

std::string deployment_value(const char* name) {
    char value[128]{};
    size_t length=sizeof(value);
    if (sysctlbyname(name,value,&length,nullptr,0) || length==0 || length>sizeof(value)) return {};
    value[sizeof(value)-1]='\0';
    return value;
}

void description(std::ostream& out, const Device& d) {
    out << std::setprecision(12) << "{\"id\":" << d.id << ",\"uid\":";
    quote(out,d.uid);
    out << ",\"name\":";
    quote(out,d.name);
    out << ",\"hardware_model\":";
    quote(out,deployment_value("hw.model"));
    out << ",\"os_build\":";
    quote(out,deployment_value("kern.osversion"));
    out << ",\"transport\":\"built-in\",\"nominal_rate\":" << d.rate
        << ",\"buffer_frames\":" << d.period << ",\"output_channels\":" << d.channels
        << ",\"compatible\":" << d.compatible;
    property(out,"actual_rate_hz",read<Float64>(d.id,kAudioDevicePropertyActualSampleRate));
    property(out,"default_output_id",read<UInt32>(system,kAudioHardwarePropertyDefaultOutputDevice));
    property(out,"system_output_id",read<UInt32>(system,kAudioHardwarePropertyDefaultSystemOutputDevice));
    property(out,"master_volume_scalar",d.master);
    property(out,"left_volume_scalar",d.left);
    property(out,"right_volume_scalar",d.right);
    property(out,"mute",d.muted);
    property(out,"safety_offset_frames",read<UInt32>(d.id,kAudioDevicePropertySafetyOffset,output));
    property(out,"device_latency_frames",read<UInt32>(d.id,kAudioDevicePropertyLatency,output));
    property(out,"stream_latency_frames",read<UInt32>(d.stream,kAudioStreamPropertyLatency));
    property(out,"clock_domain",read<UInt32>(d.id,kAudioDevicePropertyClockDomain));
    property(out,"current_data_source_id",read<UInt32>(d.id,kAudioDevicePropertyDataSource,output));
    if (auto range=read<AudioValueRange>(d.id,kAudioDevicePropertyBufferFrameSizeRange))
        out << ",\"buffer_range\":[" << range->mMinimum << ',' << range->mMaximum << ']';
    out << ",\"supported_rates\":[";
    bool first=true;
    for (auto range:list<AudioValueRange>(d.id,kAudioDevicePropertyAvailableNominalSampleRates)) {
        if (!first) out << ',';
        first=false;
        out << '[' << range.mMinimum << ',' << range.mMaximum << ']';
    }
    auto describe_format=[&out](const char* name, const AudioStreamBasicDescription& f) {
        out << "],\"" << name << "\":[" << f.mSampleRate << ',' << f.mFormatID << ',' << f.mFormatFlags << ','
            << f.mBytesPerFrame << ',' << f.mChannelsPerFrame << ',' << f.mBitsPerChannel;
    };
    describe_format("virtual_asbd",d.format);
    describe_format("physical_asbd",d.physical);
    mach_timebase_info_data_t timebase{};
    mach_timebase_info(&timebase);
    out << "],\"host_timebase\":[" << timebase.numer << ',' << timebase.denom << "]}\n";
}
}

extern "C" int tom_device_probe(const char* uid, char* dst, size_t size) {
    auto device=find(uid);
    if (!device) return 0;
    std::ostringstream out;
    description(out,*device);
    std::string json=out.str();
    if (json.size()>=size) return -1;
    memcpy(dst,json.c_str(),json.size()+1);
    return device->compatible ? 1 : 2;
}

namespace {
struct Event {
    uint64_t begin, submit, end, now_host, output_host, media_start, queued, sequence;
    double output_sample, now_sample;
    uint32_t flags, now_flags, phase, frames, valid;
};

struct Snapshot {
    uint64_t written, consumed, device_frames, underrun, padding, warm, drain, peak, callbacks,
        late, callback_overruns, clock_faults, diagnostic_lost;
    uint32_t done, failed;
};

struct Runtime {
    Device device;
    AudioDeviceIOProcID io{};
    bool running{};
    const uint64_t warm_cycles, drain_cycles, stride;
    const bool pcm;
    const float ceiling;
    const uint64_t safety_ticks, period_ticks;
    std::vector<float> ring, capture;
    std::vector<Event> trace;
    std::atomic<uint64_t> read_at{0},write_at{0},trace_read{0},trace_write{0};
    std::atomic<uint64_t> device_frames{0}, underrun{0}, padding{0}, warm{0}, drain{0}, peak{0},
        callbacks{0}, late{0}, callback_overruns{0},clock_faults{0},diagnostic_lost{0};
    std::atomic<bool> finished{false}, done{false}, failed{false};
    bool saw_clock=false;
    double next_sample=0;
    uint64_t last_host=0, warmed=0, drained=0;

    Runtime(Device d, unsigned capacity, unsigned warmup, unsigned tail, unsigned slots, unsigned step,
            bool recording, float cap)
        : device(std::move(d)),warm_cycles(warmup),drain_cycles(tail),stride(step),pcm(recording),ceiling(cap),
          safety_ticks(ticks(read<UInt32>(device.id,kAudioDevicePropertySafetyOffset,output).value_or(0))),
          period_ticks(ticks(device.period)),ring(capacity),
          capture(recording ? size_t(slots)*device.period*2:0),trace(slots) {}

    uint64_t ticks(uint64_t frames) const {
        return AudioConvertNanosToHostTime(static_cast<uint64_t>(frames * 1e9 / device.rate));
    }

    OSStatus stop() {
        if (running) {
            auto result=AudioDeviceStop(device.id,io);
            if (result) return result;
            running=false;
        }
        if (io) {
            auto result=AudioDeviceDestroyIOProcID(device.id,io);
            if (result) return result;
            io=nullptr;
        }
        return 0;
    }

    static OSStatus callback(AudioObjectID,const AudioTimeStamp* now,const AudioBufferList*,const AudioTimeStamp*,
                             AudioBufferList* out,const AudioTimeStamp* when,void* raw) noexcept {
        auto& r=*static_cast<Runtime*>(raw);
        const auto begin=mach_absolute_time();
        if (!out || out->mNumberBuffers!=1 || out->mBuffers[0].mNumberChannels!=2 ||
            !out->mBuffers[0].mData || out->mBuffers[0].mDataByteSize!=r.device.period*8) {
            if (out) for (UInt32 i=0;i<out->mNumberBuffers;i++) {
                auto& b=out->mBuffers[i];
                if (b.mData) memset(b.mData,0,b.mDataByteSize);
            }
            r.failed.store(true,std::memory_order_release);
            return 0;
        }
        auto& buffer=out->mBuffers[0];
        auto* dest=static_cast<float*>(buffer.mData);
        const uint32_t frames=r.device.period;
        memset(dest,0,buffer.mDataByteSize);
        if (r.done.load(std::memory_order_relaxed) || r.failed.load(std::memory_order_relaxed)) return 0;
        const auto seq=r.callbacks.fetch_add(1,std::memory_order_relaxed);
        const auto pos=r.read_at.load(std::memory_order_relaxed);
        const bool eos=r.finished.load(std::memory_order_acquire);
        const auto queued=r.write_at.load(std::memory_order_acquire)-pos;
        const uint32_t phase=r.warmed<r.warm_cycles ? 0 : (eos && queued==0 ? 2 : 1);
        const uint32_t valid=phase==1 ? static_cast<uint32_t>(std::min<uint64_t>(queued,frames)) : 0;
        for (uint32_t i=0;i<valid;i++) {
            const auto value=r.ring[(pos+i)%r.ring.size()];
            dest[2*i]=dest[2*i+1]=value;
        }
        const auto submit=mach_absolute_time();
        r.read_at.store(pos+valid,std::memory_order_release);
        r.peak.store(std::max(queued,r.peak.load(std::memory_order_relaxed)),std::memory_order_relaxed);
        if (phase==0) {++r.warmed; r.warm.fetch_add(frames,std::memory_order_relaxed);}
        else if (phase==2) {++r.drained;r.drain.fetch_add(frames,std::memory_order_relaxed);}
        else if (eos) r.padding.fetch_add(frames-valid,std::memory_order_relaxed);
        else r.underrun.fetch_add(frames-valid,std::memory_order_relaxed);
        r.device_frames.fetch_add(frames,std::memory_order_relaxed);
        const bool clock_ok=when && now && (when->mFlags&3)==3 && (now->mFlags&3)==3 &&
            std::isfinite(when->mSampleTime) && when->mHostTime>0;
        if (!clock_ok || (r.saw_clock && (r.next_sample!=when->mSampleTime || when->mHostTime<=r.last_host)))
            r.clock_faults.fetch_add(1,std::memory_order_relaxed);
        if (clock_ok) {
            r.saw_clock=true;
            r.next_sample=when->mSampleTime+frames;
            r.last_host=when->mHostTime;
            if (phase==1 && (when->mHostTime<r.safety_ticks || submit>when->mHostTime-r.safety_ticks))
                r.late.fetch_add(1,std::memory_order_relaxed);
        }
        const auto w=r.trace_write.load(std::memory_order_relaxed);
        const bool sampled=!r.trace.empty() && seq%r.stride==0;
        const bool record=sampled && w-r.trace_read.load(std::memory_order_acquire)<r.trace.size();
        const auto slot=record ? w%r.trace.size() : 0;
        if (record && r.pcm) memcpy(r.capture.data()+slot*frames*2,dest,buffer.mDataByteSize);
        if (sampled && !record) r.diagnostic_lost.fetch_add(1,std::memory_order_relaxed);
        const auto end=mach_absolute_time();
        if (end-begin>r.period_ticks) r.callback_overruns.fetch_add(1,std::memory_order_relaxed);
        if (record) {
            r.trace[slot]={begin,submit,end,now?now->mHostTime:0,when?when->mHostTime:0,pos,queued,seq,
                when?when->mSampleTime:0,now?now->mSampleTime:0,when?when->mFlags:0,now?now->mFlags:0,phase,frames,valid};
            r.trace_write.store(w+1,std::memory_order_release);
        }
        if (phase==2 && r.drained>=r.drain_cycles) r.done.store(true,std::memory_order_release);
        return 0;
    }
};
static_assert(std::atomic<uint64_t>::is_always_lock_free);
static_assert(std::atomic<bool>::is_always_lock_free);
}

extern "C" void* tom_hal_open(const char* uid,uint32_t rate,uint32_t period,uint32_t ring,uint32_t warm,
                              uint32_t drain,uint32_t slots,uint32_t stride,bool pcm,float cap) noexcept {
    try {
        auto d=find(uid);
        if (!d || !d->compatible || d->rate!=rate || d->period!=period ||
            d->master.value_or(d->left.value_or(1))>0.1f ||
            !std::isfinite(cap) || cap<=0 || cap>1.0f ||
            ring<period || ring>65536 || slots>4096 || stride==0 ||
            (pcm && uint64_t(slots)*period*8>64*1024*1024)) return nullptr;
        return new Runtime(std::move(*d),ring,warm,drain,slots,stride,pcm,cap);
    } catch (...) {return nullptr;}
}

extern "C" bool tom_hal_bound(void* raw) noexcept {
    auto& r=*static_cast<Runtime*>(raw);
    const auto uid=read<CFStringRef>(r.device.id,kAudioDevicePropertyDeviceUID);
    if (!uid || !*uid) return false;
    const auto same=CFStringCompare(*uid,CFSTR("BuiltInSpeakerDevice"),0)==kCFCompareEqualTo;
    CFRelease(*uid);
    const auto format=read<AudioStreamBasicDescription>(r.device.stream,kAudioStreamPropertyVirtualFormat);
    return same && format && format->mFormatID==r.device.format.mFormatID &&
        format->mFormatFlags==r.device.format.mFormatFlags &&
        format->mChannelsPerFrame==r.device.format.mChannelsPerFrame &&
        format->mBytesPerFrame==r.device.format.mBytesPerFrame &&
        read<UInt32>(r.device.id,kAudioDevicePropertyDeviceIsAlive)==1 &&
        read<Float64>(r.device.id,kAudioDevicePropertyNominalSampleRate)==r.device.rate &&
        read<UInt32>(r.device.id,kAudioDevicePropertyBufferFrameSize)==r.device.period &&
        read<Float32>(r.device.id,kAudioDevicePropertyVolumeScalar,output)==r.device.master &&
        read<Float32>(r.device.id,kAudioDevicePropertyVolumeScalar,output,1)==r.device.left &&
        read<Float32>(r.device.id,kAudioDevicePropertyVolumeScalar,output,2)==r.device.right &&
        read<UInt32>(r.device.id,kAudioDevicePropertyMute,output)==r.device.muted;
}

extern "C" int tom_hal_start(void* raw) noexcept {
    auto& r=*static_cast<Runtime*>(raw);
    if (r.running || r.io || !tom_hal_bound(raw)) return -1;
    auto status=AudioDeviceCreateIOProcID(r.device.id,Runtime::callback,&r,&r.io);
    if (!status) status=AudioDeviceStart(r.device.id,r.io);
    if (status) {r.stop();return status;}
    r.running=true;
    return 0;
}
extern "C" int tom_hal_stop(void* raw) noexcept {return static_cast<Runtime*>(raw)->stop();}
extern "C" uint64_t tom_hal_host() noexcept {return mach_absolute_time();}
extern "C" void tom_hal_release(void* raw) noexcept {
    auto* r=static_cast<Runtime*>(raw);
    // If a faulty driver refuses to stop, do not free the registered callback's context.
    if (!r->stop()) delete r;
}
extern "C" void tom_hal_eos(void* raw) noexcept {
    static_cast<Runtime*>(raw)->finished.store(true,std::memory_order_release);
}
extern "C" int tom_hal_push(void* raw,const float* pcm,uint32_t count,uint32_t high) noexcept {
    auto& r=*static_cast<Runtime*>(raw);
    if (!count || count>r.device.period || high>r.ring.size() ||
        r.failed.load(std::memory_order_acquire) || r.finished.load(std::memory_order_acquire)) return -1;
    const auto write=r.write_at.load(std::memory_order_relaxed);
    const auto index=r.read_at.load(std::memory_order_acquire);
    if (write-index+count>high) return 0;
    for (unsigned i=0;i<count;i++) if (!std::isfinite(pcm[i]) || std::abs(pcm[i])>r.ceiling) return -2;
    for (unsigned i=0;i<count;i++) r.ring[(write+i)%r.ring.size()]=pcm[i];
    r.write_at.store(write+count,std::memory_order_release);
    return 1;
}
extern "C" void tom_hal_snapshot(void* raw,Snapshot* out) noexcept {
    const auto& r=*static_cast<Runtime*>(raw);
    *out={r.write_at.load(),r.read_at.load(),r.device_frames.load(),r.underrun.load(),r.padding.load(),
          r.warm.load(),r.drain.load(),r.peak.load(),r.callbacks.load(),r.late.load(),r.callback_overruns.load(),
          r.clock_faults.load(),r.diagnostic_lost.load(),r.done.load(),r.failed.load()};
}
extern "C" int tom_hal_take(void* raw,Event* event,float* samples,size_t cap) noexcept {
    auto& r=*static_cast<Runtime*>(raw);
    const auto read=r.trace_read.load(std::memory_order_relaxed);
    if (read==r.trace_write.load(std::memory_order_acquire)) return 0;
    if (r.pcm && cap<r.device.period*2) return -1;
    const auto slot=read%r.trace.size();
    *event=r.trace[slot];
    if (r.pcm) memcpy(samples,r.capture.data()+slot*r.device.period*2,r.device.period*8);
    r.trace_read.store(read+1,std::memory_order_release);
    return 1;
}
