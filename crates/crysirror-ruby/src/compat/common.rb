# SPDX-License-Identifier: MPL-2.0
# Library shared by the Ruby 1.8 and 1.9 dialects.

$/ = "\n" unless $/
$; = nil
$, = nil
module Zlib
  class Error < StandardError; end
  class StreamEnd < Error; end
  class NeedDict < Error; end
  class DataError < Error; end
  class StreamError < Error; end
  class MemError < Error; end
  class BufError < Error; end
  class VersionError < Error; end
  class GzipFile < Object
    class Error < Zlib::Error; end
  end

  NO_COMPRESSION = 0
  BEST_SPEED = 1
  BEST_COMPRESSION = 9
  DEFAULT_COMPRESSION = -1
  FILTERED = 1
  HUFFMAN_ONLY = 2
  DEFAULT_STRATEGY = 0
  MAX_WBITS = 15
  DEF_MEM_LEVEL = 8
  MAX_MEM_LEVEL = 9
  NO_FLUSH = 0
  SYNC_FLUSH = 2
  FULL_FLUSH = 3
  FINISH = 4
  BINARY = 0
  ASCII = 1
  UNKNOWN = 2
  VERSION = "0.6.0"
  ZLIB_VERSION = "1.2.3"

  def self.__call(op, data, n, err = DataError)
    status, value = __cr_zlib(op, data.to_s, n)
    raise err, value unless status == 0
    value
  end

  def self.crc32(str = nil, crc = 0)
    str ? __call("crc32", str, crc) : 0
  end

  def self.adler32(str = nil, adler = 1)
    str ? __call("adler32", str, adler) : 1
  end

  def self.crc_table
    (0...256).map { |n| c = n; 8.times { c = (c & 1) != 0 ? 0xedb88320 ^ (c >> 1) : c >> 1 }; c }
  end

  def self.zlib_version
    ZLIB_VERSION
  end

  def self.deflate(str, level = DEFAULT_COMPRESSION)
    Deflate.deflate(str, level)
  end

  def self.inflate(str)
    Inflate.inflate(str)
  end

  class ZStream
    def initialize
      @buffer = ""
      __cr_set_binary(@buffer)
      @closed = false
      @finished = false
      @total_in = 0
      @total_out = 0
    end
    attr_reader :total_in, :total_out
    def close
      @closed = true
      nil
    end
    alias end close
    def closed?
      @closed
    end
    alias ended? closed?
    def finished?
      @finished
    end
    alias stream_end? finished?
    def reset
      @buffer = ""
      __cr_set_binary(@buffer)
      @finished = false
      nil
    end
    def data_type
      BINARY
    end
    def avail_in
      @buffer.size
    end
    def avail_out
      0
    end
    def flush_next_out
      ""
    end
    def finish
      ""
    end
    def __feed(str)
      raise Zlib::Error, "stream is not ready" if @closed
      @buffer << str.to_s if str
      @total_in += str.to_s.size if str
    end
  end

  class Deflate < ZStream
    def self.deflate(str, level = DEFAULT_COMPRESSION)
      Zlib.__call("deflate", str, level, StreamError)
    end
    def initialize(level = DEFAULT_COMPRESSION, wbits = MAX_WBITS, *rest)
      super()
      @level = level || DEFAULT_COMPRESSION
      @wbits = wbits || MAX_WBITS
    end
    def <<(str)
      __feed(str)
      self
    end
    def deflate(str, flush = NO_FLUSH)
      __feed(str)
      flush == FINISH ? finish : ""
    end
    def flush(flush = SYNC_FLUSH)
      flush == FINISH ? finish : ""
    end
    def finish
      op = @wbits < 0 ? "deflate_raw" : (@wbits > 15 ? "gzip" : "deflate")
      out = Zlib.__call(op, @buffer, @level, StreamError)
      @buffer = ""
      @finished = true
      @total_out += out.size
      out
    end
    def params(level, strategy)
      @level = level
      nil
    end
    def set_dictionary(dict)
      dict
    end
  end

  class Inflate < ZStream
    def self.inflate(str)
      Zlib.__call("inflate", str, MAX_WBITS)
    end
    def initialize(wbits = MAX_WBITS)
      super()
      @wbits = wbits || MAX_WBITS
    end
    def <<(str)
      __feed(str)
      self
    end
    def inflate(str)
      __feed(str)
      return "" if @buffer.empty?
      out = Zlib.__call("inflate", @buffer, @wbits)
      @buffer = ""
      @finished = true
      @total_out += out.size
      out
    end
    def finish
      inflate(nil)
    end
    def sync(str)
      false
    end
    def sync_point?
      false
    end
    def set_dictionary(dict)
      dict
    end
  end

  def self.gzip(str, level = nil)
    __call("gzip", str, level || DEFAULT_COMPRESSION, StreamError)
  end

  def self.gunzip(str)
    __call("gunzip", str, 0, GzipFile::Error)
  end

  class GzipReader < GzipFile
    include Enumerable
    def self.open(path)
      gz = new(File.open(path, "rb"))
      return gz unless block_given?
      begin
        yield gz
      ensure
        gz.close
      end
    end
    def self.wrap(io)
      gz = new(io)
      block_given? ? yield(gz) : gz
    end
    def initialize(io, opts = nil)
      @io = io
      @data = Zlib.gunzip(io.read)
      @pos = 0
    end
    def read(len = nil)
      if len.nil?
        r = @data[@pos..-1] || ""
        @pos = @data.size
        return r
      end
      return nil if @pos >= @data.size && len > 0
      r = @data[@pos, len]
      @pos += r.size
      r
    end
    def gets(sep = "\n")
      return nil if @pos >= @data.size
      i = @data.index(sep, @pos)
      stop = i ? i + sep.size : @data.size
      r = @data[@pos...stop]
      @pos = stop
      r
    end
    def each_line(sep = "\n")
      while (l = gets(sep))
        yield l
      end
      self
    end
    alias each each_line
    def eof?
      @pos >= @data.size
    end
    alias eof eof?
    def rewind
      @pos = 0
    end
    def pos
      @pos
    end
    def close
      @io.close if @io.respond_to?(:close)
      nil
    end
    def finish
      @io
    end
  end

  class GzipWriter < GzipFile
    def self.open(path, level = nil)
      gz = new(File.open(path, "wb"), level)
      return gz unless block_given?
      begin
        yield gz
      ensure
        gz.close
      end
    end
    def self.wrap(io, level = nil)
      gz = new(io, level)
      block_given? ? yield(gz) : gz
    end
    def initialize(io, level = nil, strategy = nil)
      @io = io
      @level = level
      @buf = ""
      __cr_set_binary(@buf)
    end
    def write(*strs)
      strs.each { |s| @buf << s.to_s }
      strs.inject(0) { |n, s| n + s.to_s.size }
    end
    def <<(s)
      write(s)
      self
    end
    def print(*a)
      write(*a)
      nil
    end
    def puts(*a)
      a.each { |s| s = s.to_s; write(s); write("\n") unless s.end_with?("\n") }
      nil
    end
    def finish
      @io.write(Zlib.gzip(@buf, @level))
      @io
    end
    def close
      io = finish
      io.close if io.respond_to?(:close)
      io
    end
    def mtime=(t)
      t
    end
    def orig_name=(n)
      n
    end
  end
end

class Range
  unless method_defined?(:step)
    def step(n = 1, &block)
      return to_enum(:step, n) unless block
      raise ArgumentError, "step can't be negative" if n < 0
      raise ArgumentError, "step can't be 0" if n == 0
      v = self.begin
      if v.is_a?(Numeric)
        while exclude_end? ? v < self.end : v <= self.end
          yield v
          v += n
        end
      else
        i = 0
        each { |x| yield x if i % n == 0; i += 1 }
      end
      self
    end
  end
end

class Hash
  unless method_defined?(:index)
    def index(value)
      key(value)
    end
  end
end
