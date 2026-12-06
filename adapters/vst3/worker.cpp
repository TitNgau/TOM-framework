// Processor lifecycle and SDK wiring adapted from TOM E05-R native/plugin.cpp.
#include "pluginterfaces/vst/ivstaudioprocessor.h"
#include "pluginterfaces/vst/ivsteditcontroller.h"
#include "public.sdk/source/common/memorystream.h"
#include "public.sdk/source/vst/hosting/hostclasses.h"
#include "public.sdk/source/vst/hosting/module.h"
#include "public.sdk/source/vst/hosting/parameterchanges.h"
#include "public.sdk/source/vst/hosting/plugprovider.h"
#include "public.sdk/source/vst/utility/stringconvert.h"

#include <algorithm>
#include <cstring>
#include <memory>
#include "pluginterfaces/vst/ivstprocesscontext.h"
#include <array>
#include <bit>
#include <chrono>
#include <limits>
#include <iomanip>
#include <cmath>
#include <cstdio>
#include <iostream>
#include <map>
#include <sstream>
#include <stdexcept>
#include <string>
#include <unistd.h>
#include <vector>

using namespace Steinberg;
using namespace Steinberg::Vst;

static void require(bool condition, const char* message) {
    if (!condition) throw std::runtime_error(message);
}

static std::string quoted(const std::string& s) {
    std::string json = "\"";
    for (unsigned char c : s) {
        if (c == '"' || c == '\\') json += '\\';
        json += c < 32 ? ' ' : static_cast<char>(c);
    }
    return json + '"';
}

class Processor {
    IPtr<IComponent> component;
    IPtr<IAudioProcessor> processor;
    IPtr<IEditController> controller;
    int channels, maxBlock;
    double rate;
    bool active = false;
    bool processing = false;
    int64 time = 0;
    std::array<std::vector<float>, 2> input, output;
    ParameterChanges inputs{128}, outputs{128};
    std::map<ParamID, ParamValue> pending;
    std::map<ParamID, ParameterInfo> params;

public:
    Processor(PlugProvider& provider, int channels, int maxBlock, double rate)
    : component(owned(provider.getComponent())),
      processor(FUnknownPtr<IAudioProcessor>(component)),
      controller(owned(provider.getController())),
      channels(channels), maxBlock(maxBlock), rate(rate) {
        require(component && processor, "processor interface unavailable");
        require(component->getBusCount(kAudio,kInput)==1 && component->getBusCount(kAudio,kOutput)==1,
                "only one input and one output audio bus supported");
        auto arrangement = channels == 1 ? SpeakerArr::kMono : SpeakerArr::kStereo;
        require(processor->setBusArrangements(&arrangement,1,&arrangement,1)==kResultOk,
                "plugin rejected requested bus layout");
        require(processor->canProcessSampleSize(kSample32)==kResultOk, "float32 unsupported");
        require(component->activateBus(kAudio,kInput,0,true)==kResultOk &&
                component->activateBus(kAudio,kOutput,0,true)==kResultOk, "cannot activate audio buses");
        ProcessSetup setup{kRealtime,kSample32,maxBlock,rate};
        require(processor->setupProcessing(setup)==kResultOk, "setupProcessing failed");
        for(int channel=0; channel<channels; ++channel) {
            input[channel].resize(maxBlock);
            output[channel].resize(maxBlock);
        }
        if (controller) {
            require(controller->getParameterCount() <= 512, "parameter budget exceeded");
            for (int32 i=0;i<controller->getParameterCount();++i) {
                ParameterInfo info{};
                if (controller->getParameterInfo(i,info)==kResultOk) params.emplace(info.id, info);
            }
        }
    }
    ~Processor() { stop(); }
    void start() {
        if (processing) return;
        require(component->setActive(true)==kResultOk, "setActive failed");
        active=true;
        const auto status=processor->setProcessing(true);
        require(status==kResultOk || status==kNotImplemented, "setProcessing failed");
        processing=true;
    }
    void stop() noexcept {
        if (processing) processor->setProcessing(false);
        if (active) component->setActive(false);
        processing=active=false;
    }
    void describe(std::ostream& response) {
        response << "\"latency\":" << processor->getLatencySamples() << ",\"tail\":" << processor->getTailSamples()
            << ",\"sample_rate\":" << rate << ",\"channels\":" << channels << ",\"max_frames\":" << maxBlock << ",\"parameters\":[";
        bool first=true;
        for(const auto& [id, p]:params) {
            if(!first) response << ',';
            first=false;
            response<<"{\"id\":"<<id<<",\"title\":"<<quoted(StringConvert::convert(p.title))
              <<",\"default\":"<<p.defaultNormalizedValue<<",\"normalized\":"<<controller->getParamNormalized(id)
              <<",\"steps\":"<<p.stepCount<<",\"flags\":"<<p.flags<<'}';
        }
        response << "]}";
    }
    void set(ParamID id, double value) {
        require(params.contains(id) && !(params.at(id).flags & ParameterInfo::kIsReadOnly), "parameter unavailable");
        require(std::isfinite(value) && value>=0 && value<=1, "invalid parameter");
        require(controller->setParamNormalized(id, value)==kResultOk,"parameter rejected");
        require(pending.size() < 128 || pending.contains(id), "parameter queue budget");
        pending[id]=value;
    }
    uint64_t compute(const float* source, float* result, int frames) {
        require(frames>0 && frames<=maxBlock,"invalid audio block size");
        require(processing, "processor inactive");
        std::array<Sample32*,2> ins{},outs{};
        for(int ch=0;ch<channels;++ch) {
            for (int n = 0; n < frames; ++n) input[ch][n] = source[n * channels + ch];
            std::fill_n(output[ch].begin(), frames, 0);
            ins[ch]=input[ch].data(); outs[ch]=output[ch].data();
        }
        AudioBusBuffers in{},out{};
        in.numChannels=out.numChannels=channels;
        in.channelBuffers32=ins.data(); out.channelBuffers32=outs.data();
        inputs.clearQueue(); outputs.clearQueue();
        for(auto [id,value]:pending) {
            int32 index=0;
            auto* queue=inputs.addParameterData(id,index);
            require(queue && queue->addPoint(0,value,index)==kResultOk,"parameter queue rejected");
        }
        pending.clear();
        ProcessContext context{};
        context.sampleRate=rate;
        context.projectTimeSamples=time;
        context.continousTimeSamples=time;
        context.state=ProcessContext::kPlaying | ProcessContext::kContTimeValid;
        ProcessData data{};
        data.processMode=kRealtime; data.symbolicSampleSize=kSample32; data.numSamples=frames;
        data.numInputs=data.numOutputs=1; data.inputs=&in; data.outputs=&out;
        data.inputParameterChanges=&inputs; data.outputParameterChanges=&outputs;
        data.processContext=&context;
        const auto beginning = std::chrono::steady_clock::now();
        require(processor->process(data)==kResultOk,"process failed");
        const auto elapsed = std::chrono::steady_clock::now() - beginning;
        for(int n=0;n<frames;++n) for(int ch=0;ch<channels;++ch)
            result[n*channels+ch]=output[ch][n];
        time+=frames;
        return std::chrono::duration_cast<std::chrono::nanoseconds>(elapsed).count();
    }
    uint32 latency() const { return processor->getLatencySamples(); }
    uint32 tail() const { return processor->getTailSamples(); }
    size_t state(char* target,size_t capacity) {
        MemoryStream stream;
        require(component->getState(&stream)==kResultOk && stream.getSize()>0 && static_cast<size_t>(stream.getSize())<=capacity, "state unavailable");
        memcpy(target,stream.getData(),stream.getSize());
        return stream.getSize();
    }
    void restore(char* source,size_t count) {
        require(time==0 && !processing,"restore requires initial state");
        MemoryStream stream(source,count);

        require(component->setState(&stream)==kResultOk,"restore rejected");
        if(controller) {
            MemoryStream state(source,count);
            const auto result=controller->setComponentState(&state);
            require(result==kResultOk || result==kNotImplemented,"controller rejected saved state");
        }
    }
};

namespace {
constexpr uint32_t max_config = 256 * 1024;
constexpr uint32_t max_units = 8192;
static_assert(std::endian::native == std::endian::little);

enum Command : uint32_t { Activate = 1, Audio = 2, Parameter = 3, Save = 4, Restore = 5, Stop = 6, Describe = 7 };

void send(FILE* wire, uint32_t status, const void* data = nullptr, uint32_t size = 0) {
    const uint32_t header[] = {status, size};
    require(fwrite(header, sizeof header, 1, wire) == 1 &&
        (size == 0 || fwrite(data, size, 1, wire) == 1) && fflush(wire) == 0, "short protocol write");
}
void send(FILE* wire, const std::string& message) {
    require(message.size() <= max_config, "discovery exceeds budget");
    send(wire, 0, message.data(), static_cast<uint32_t>(message.size()));
}
std::string description(Processor& processor, const VST3::Hosting::ClassInfo& cls) {
    std::ostringstream out;
    out << std::setprecision(17) << "{\"class_id\":" << quoted(cls.ID().toString())
        << ",\"name\":" << quoted(cls.name()) << ",\"vendor\":" << quoted(cls.vendor())
        << ",\"version\":" << quoted(cls.version()) << ',';
    processor.describe(out);
    return out.str();
}

int serve(FILE* wire, const char* path, const std::string& class_id, int channels, int limit, int rate) {
    require((channels == 1 || channels == 2) && limit > 0 && limit <= max_units &&
        rate >= 8000 && rate <= 384000, "unsupported host configuration");
    std::string error;
    auto module = VST3::Hosting::Module::create(path, error);
    if (!module) throw std::runtime_error(error);
    auto host = owned(new HostApplication());
    PluginContextFactory::instance().setPluginContext(host);
    struct ResetContext { ~ResetContext() { PluginContextFactory::instance().setPluginContext(nullptr); } } reset;
    auto factory = module->getFactory();
    auto classes = factory.classInfos();
    auto cls = std::find_if(classes.begin(), classes.end(), [&class_id](const auto& c) {
        return c.category() == kVstAudioEffectClass && (class_id.empty() || c.ID().toString() == class_id);
    });
    require(cls != classes.end(), "audio class unavailable");
    require(!class_id.empty() || std::count_if(classes.begin(), classes.end(), [](const auto& c) {
        return c.category() == kVstAudioEffectClass;
    }) == 1, "explicit class required for multi-class module");
    auto provider = owned(new PlugProvider(factory, *cls, true));
    require(provider->initialize(), "VST3 initialize failed");
    Processor processor(*provider, channels, limit, rate);
    std::vector<float> input(limit * channels), output(limit * channels);
    std::vector<char> buffer(max_config);
    const auto info = [&] { return description(processor, *cls); };
    send(wire, info());
    uint32_t activation_latency = 0;
    uint32_t activation_tail = 0;
    bool active = false;
    for (;;) {
        uint32_t header[2];
        size_t got = fread(header, 1, sizeof header, stdin);
        if (got == 0 && feof(stdin)) return 0;
        require(got == sizeof header && header[1] <= buffer.size(), "invalid request frame");
        const uint32_t count = header[1];
        switch (header[0]) {
        case Activate:
            require(count == 0 && !active, "invalid activation");
            processor.start();
            active = true;
            activation_latency = processor.latency();
            activation_tail = processor.tail();
            send(wire, info());
            break;
        case Audio: {
            require(active && count > 0 && count % (sizeof(float) * channels) == 0 &&
                count <= input.size() * sizeof(float), "invalid PCM frame");
            require(fread(input.data(), count, 1, stdin) == 1, "short PCM request");
            const auto elapsed = processor.compute(input.data(), output.data(), count / (sizeof(float) * channels));
            require(activation_latency == processor.latency() && activation_tail == processor.tail(),
                "plugin delay or tail changed; requires new generation");
            memcpy(buffer.data(),output.data(),count);
            memcpy(buffer.data()+count,&elapsed,sizeof elapsed);
            send(wire, 0, buffer.data(), count + sizeof elapsed);
            break;
        }
        case Parameter: {
            uint32_t id;
            double value;
            require(count == sizeof id + sizeof value && fread(&id, sizeof id, 1, stdin) == 1 &&
                fread(&value, sizeof value, 1, stdin) == 1, "invalid parameter frame");
            processor.set(id, value);
            send(wire, 0);
            break;
        }
        case Save:
            require(count == 0, "invalid save frame");
            send(wire, 0, buffer.data(), static_cast<uint32_t>(processor.state(buffer.data(), buffer.size())));
            break;
        case Restore:
            require(!active && count > 0 && fread(buffer.data(), count, 1, stdin) == 1, "invalid restore frame");
            processor.restore(buffer.data(), count);
            send(wire, 0);
            break;
        case Describe:
            require(count == 0, "invalid discovery frame");
            send(wire, info());
            break;
        case Stop:
            require(count == 0, "invalid stop frame");
            processor.stop();
            send(wire, 0);
            return 0;
        default:
            throw std::runtime_error("unknown VST3 worker command");
        }
    }
}
}

int main(int argc, char** argv) {
    if (argc != 6) return 2;
    // A native module might print to stdout. Keep its messages off the media wire.
    std::unique_ptr<FILE, decltype(&fclose)> wire(fdopen(dup(STDOUT_FILENO), "wb"), fclose);
    if (!wire || dup2(STDERR_FILENO, STDOUT_FILENO) < 0) return 2;
    try {
        return serve(wire.get(), argv[1], argv[2], std::stoi(argv[3]), std::stoi(argv[4]), std::stoi(argv[5]));
    } catch (const std::exception& error) {
        try { send(wire.get(), 1, error.what(), static_cast<uint32_t>(strlen(error.what()))); }
        catch (...) {}
        return 3;
    }
}
